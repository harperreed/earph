# Packaged Linux listener journey

Run `./check-window PACKAGE_DIRECTORY RETAINED_AC37_NETWORK_FIXTURE NEW_RESULT_DIRECTORY` to replay the journey. The package comes from the source commit in `gui-acceptance.json`. Supply the retained network fixture from the [previous Ubuntu journey](../packaged-correction-journey-20261126/README.md). The runner checks the package manifest, executables, server fixture and operator inputs before starting.

The harness creates a private Music Assistant server and Secret Service. It uses the existing terminal pairing procedure with a generated identity. It starts the owner with an empty queue, no output and no consent. The visible Ubuntu window then controls every player action. Read-only owner requests corroborate what appears in the window.

The operator adds a generated track and selects an unavailable output. It checks the muted failure, stops the session, chooses a working software output and retains the track. It imports the same AutoEq source into separate local and Sendspin profiles. It applies the plain and corrected local profiles and inspects the compiled filter. After local playback finishes, the same window joins Music Assistant. It reviews and applies the Sendspin profile, inspects the active filter and approves the output before unmuting. The imported filter and both output periods use a 256-frame quantum.

The packaged application runs in Xvfb with AT-SPI. The display container has no network, sound devices or shared desktop. The owner and Music Assistant use an isolated bridge with no published ports. The ALSA endpoints capture the actual local and network samples. The server starts its own queue after the listener joins.

Raw captures, screenshots, owner snapshots and operator logs stay in the private results directory. The receipt records the verified hashes and the scope of the run. First-time pairing still uses a terminal. The Linux software run does not measure physical output or macOS behavior.
