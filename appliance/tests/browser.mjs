// ABOUTME: Exercises first-use, DAC selection and saved EQ with a real browser and receiver.
// ABOUTME: Uses an isolated ALSA endpoint and private state without touching a sound card.
import "../../scripts/qualification-workspace.mjs";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "../../target/progress-browser/node_modules/playwright/index.mjs";

const [binary, chrome, screenshot] = process.argv.slice(2);
if (!binary || !chrome)
  throw Error(
    "usage: node browser.mjs ROOM_BINARY CHROME_BINARY [MOBILE_SCREENSHOT]",
  );
const dir = await mkdtemp(join(process.env.EARPH_TEST_SOCKET_ROOT, "web-"));
const conf = join(dir, "alsa.conf");
await writeFile(
  conf,
  'ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\npcm.room_fixture { type null hint { show on description "Room fixture output" } }\n',
);
let service, browser;
async function start(port = "0") {
  const address = "127.0.0.1:" + port;
  service = spawn(binary, ["serve", "-state", dir, "-listen", address], {
    env: {
      ...process.env,
      HOME: dir,
      XDG_RUNTIME_DIR: dir,
      XDG_CONFIG_HOME: join(dir, "config"),
      DBUS_SESSION_BUS_ADDRESS: "unix:path=" + join(dir, "no-session"),
      ALSA_CONFIG_PATH: conf,
    },
    stdio: ["ignore", "ignore", "pipe"],
  });
  let log = "";
  service.stderr.on("data", (data) => (log += data));
  for (let i = 0; i < 200; i++) {
    const boundPort = log.match(/listening on 127\.0\.0\.1:(\d+)/)?.[1];
    if (boundPort) return "https://127.0.0.1:" + boundPort;
    if (service.exitCode !== null) break;
    await delay(50);
  }
  throw Error("Receiver failed to start: " + log);
}
async function stop() {
  if (service && service.exitCode === null && service.signalCode === null) {
    const done = once(service, "exit");
    service.kill("SIGTERM");
    const force = setTimeout(() => service.kill("SIGKILL"), 12000);
    try {
      await done;
    } finally {
      clearTimeout(force);
    }
  }
}
try {
  let url = await start();
  const key = execFileSync(binary, ["access", "-state", dir], {
    encoding: "utf8",
  }).match(/#key=([\w-]+)/)[1];
  browser = await chromium.launch({
    headless: true,
    executablePath: chrome,
    args: ["--no-proxy-server"],
  });
  const page = await browser.newPage({
    ignoreHTTPSErrors: true,
    viewport: { width: 390, height: 844 },
    isMobile: true,
  });
  await page.goto(url);
  await page.getByLabel("Access key", { exact: true }).fill(key);
  await page.getByRole("button", { name: "Open room", exact: true }).click();
  try {
    await page.waitForFunction(
      () => document.querySelector("#output")?.value === "room_fixture",
      null,
      { timeout: 8000 },
    );
  } catch (err) {
    const feedback = await page.locator("#feedback").textContent();
    const names = await page.locator("#output option").allTextContents();
    throw Error(
      "Unexpected room inventory: " + JSON.stringify({ feedback, names }),
      { cause: err },
    );
  }
  assert.equal(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
  );
  await page.getByRole("button", { name: "Sound", exact: true }).click();
  await page.getByLabel("Preset name", { exact: true }).fill("Evening");
  await page.getByLabel("Preamp (dB)").fill("-4");
  await page.getByRole("button", { name: "Add band" }).click();
  await page.getByRole("button", { name: "Save preset" }).click();
  await page.waitForFunction(
    () => document.querySelector("#presets").value === "Evening",
  );
  await page.getByRole("button", { name: "Apply saved preset" }).click();
  await page.waitForFunction(() =>
    document.querySelector("#sound-info").textContent.includes("Saved"),
  );
  if (screenshot) await page.screenshot({ path: screenshot });
  await stop();
  url = await start();
  await page.goto(url);
  await page.waitForFunction(
    () => document.querySelector("#presets")?.value === "Evening",
  );
  assert.equal(await page.locator("#preamp").inputValue(), "-4");
  assert.equal(await page.locator("#bands .band").count(), 1);
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.getByRole("button", { name: "Listening", exact: true }).click();
  assert.equal(await page.locator("#listen").isVisible(), true);
  const phone = await browser.newPage({ ignoreHTTPSErrors: true });
  // Keep the private link out of navigation error messages.
  await phone.goto(url);
  await phone.evaluate((key) => location.replace("/#key=" + key), key);
  await phone.reload();
  await phone.waitForSelector("#controls:visible");
  assert.equal(await phone.evaluate(() => location.hash), "");
  async function restartDuringRead(client, endpoint, openControls, whileOffline) {
    const failed = client.waitForEvent("requestfailed", {
      predicate: (request) => request.url() === url + endpoint,
      timeout: 8000,
    });
    await client.route(
      url + endpoint,
      async (route) => {
        await stop();
        await route.continue();
      },
      { times: 1 },
    );
    await Promise.all([openControls(), failed]);
    if (whileOffline) await whileOffline();
    await start(new URL(url).port);
    await client.locator("#controls").waitFor({
      state: "visible",
      timeout: 8000,
    });
    assert.equal(await client.locator("#presets").inputValue(), "Evening");
  }

  await restartDuringRead(phone, "/api/room", () => phone.reload());
  await restartDuringRead(
    phone,
    "/api/outputs",
    () => phone.reload(),
    () => phone.locator("#name").fill("Upstairs"),
  );
  await phone.waitForFunction(
    () => document.querySelector("#output").value === "room_fixture",
    null,
    { timeout: 8000 },
  );
  assert.equal(await phone.locator("#name").inputValue(), "Upstairs");
  console.log("PASS first output lookup recovered and preserved the room name draft");
  const signedOut = await browser.newPage({ ignoreHTTPSErrors: true });
  let settingsReads = 0, loginAttempts = 0;
  signedOut.on("request", (request) => {
    if (request.url() === url + "/api/room") settingsReads++;
    if (request.url() === url + "/api/login") loginAttempts++;
  });
  await signedOut.goto(url);
  await signedOut.locator("#access").waitFor({ state: "visible" });
  await delay(1800);
  assert.equal(settingsReads, 1);
  await signedOut.getByLabel("Access key", { exact: true }).fill(key);
  await restartDuringRead(signedOut, "/api/room", () =>
    signedOut.getByRole("button", { name: "Open room", exact: true }).click(),
  );
  assert.equal(loginAttempts, 1);
  await signedOut.waitForFunction(
    () => document.querySelector("#output").value === "room_fixture",
  );
  await signedOut.getByRole("button", { name: "Sound", exact: true }).click();
  await signedOut.getByLabel("Preset name", { exact: true }).fill("Quiet room");
  await signedOut.getByRole("button", { name: "Save preset" }).click();
  const confirmation = signedOut.getByText("Saved Quiet room.", { exact: true });
  await confirmation.waitFor();
  await stop();
  await signedOut.getByText("Failed to fetch", { exact: true }).waitFor({
    timeout: 8000,
  });
  const restored = signedOut.waitForResponse(
    (response) => response.url() === url + "/api/room" && response.ok(),
    { timeout: 8000 },
  );
  await start(new URL(url).port);
  await restored;
  await signedOut.getByText("Failed to fetch", { exact: true }).waitFor({
    state: "hidden",
    timeout: 5000,
  });
  assert.equal(await confirmation.isVisible(), true);
  console.log("PASS refresh warning cleared after reconnect and the preset confirmation remained");
  console.log("PASS settings recovery after restart with an existing session and after login");
  console.log(
    "PASS phone and desktop HTTPS controls, sole ALSA output, saved EQ and authenticated restart",
  );
} finally {
  await browser?.close();
  await stop();
  await rm(dir, { recursive: true, force: true });
}
