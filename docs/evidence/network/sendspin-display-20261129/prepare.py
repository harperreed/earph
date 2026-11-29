# ABOUTME: Builds two tagged FLAC albums and a minimal private Linux client image.
# ABOUTME: Keeps all audio, identity storage and output inside the disposable fixture.
import re
import shutil
import struct
import subprocess
import sys
import zlib
from pathlib import Path


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout.strip()


def png_chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def write_album(artist, album, file_name, title, hz, background, foreground):
    folder = case / "library" / artist / album
    folder.mkdir(parents=True)
    rows = b"".join(
        b"\0" + b"".join(bytes(foreground if 24 <= x < 72 and 24 <= y < 72 else background)
                          for x in range(96)) for y in range(96)
    )
    cover = folder / "cover.png"
    header = struct.pack(">IIBBBBB", 96, 96, 8, 2, 0, 0, 0)
    cover.write_bytes(b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", header)
                      + png_chunk(b"IDAT", zlib.compress(rows)) + png_chunk(b"IEND", b""))
    run("ffmpeg", "-hide_banner", "-loglevel", "error",
        "-f", "lavfi", "-i", f"sine=frequency={hz}:sample_rate=48000:duration=75",
        "-i", cover, "-map", "0:a", "-map", "1:v", "-ac", "2", "-c:a", "flac",
        "-c:v", "copy", "-disposition:v", "attached_pic", "-metadata", "title=" + title,
        "-metadata", "artist=" + artist, "-metadata", "album=" + album,
        "-metadata", "album_artist=" + artist, folder / file_name)


def copy_runtime(source, destination):
    output = root / destination.lstrip("/")
    output.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy(source, output)


target = Path(sys.argv[1]).resolve(strict=True)
case = target / "case"
root = target / "rootfs"
root.mkdir(mode=0o700)
write_album("Grove Quartet", "Grove Record", "01 Moss.flac", "Moss Circuit", 303,
            (35, 150, 67), (245, 208, 101))
write_album("Wren Duo", "Wren Record", "01 Violet.flac", "Violet Arc", 506,
            (164, 61, 194), (29, 151, 213))
tools = ["busybox", "gdbus", "dbus-daemon", "gnome-keyring-daemon"]
for name in tools:
    copy_runtime("/usr/bin/" + name, "/bin/" + name)
binaries = [Path("/usr/bin") / name for name in tools]
binaries += [target / "products" / name for name in ("earph", "earph-engine", "earph-credential-helper")]
for binary in binaries:
    libs = subprocess.run(["ldd", binary], capture_output=True, text=True)
    for library in re.findall(r"(?<!\S)(/[^\s]+) \(0x", libs.stdout):
        copy_runtime(library, library)
etc = root / "etc"
etc.mkdir(exist_ok=True)
(etc / "passwd").write_text("fixture:x:1000:1000:fixture:/run/home:/bin/sh\n")
(etc / "group").write_text("fixture:x:1000:\n")
(etc / "machine-id").write_text("802afb78d77a42c1a2582cfed4aa2465\n")
(etc / "alsa.conf").write_text('pcm.silence { type null }\npcm.earph_ac15 { type file slave.pcm "silence" file "/run/capture.pcm" format "raw" }\n')
