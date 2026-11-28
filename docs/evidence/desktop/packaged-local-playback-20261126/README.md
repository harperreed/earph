# Repeat the packaged Linux local playback check

Use the Ubuntu package and display image recorded in the [packaged startup qualification](../packaged-owner-startup-20261126/verification.json). Verify the four executable hashes against that record. The operator also checks the package manifest digest.

Run `./check-window DISPLAY_IMAGE PACKAGE_DIRECTORY NEW_RESULT_DIRECTORY`. The container needs the AT-SPI, Xvfb and XTest tools from the [packaged window fixture](../../packaging/ubuntu-built-runtime-20261126/attachment.json).

The desktop starts its own owner in an empty private home. The observer uses X11 mouse and keyboard input. Its engine requests are limited to `state.get` and `queue.get`. An absent PCM exercises recovery. The replacement PCM writes to a private raw file through ALSA’s file and null plugins.

Inspect `operator.log`, `observation.json` and the Xvfb frames in the result directory. The observer retains the action, accessible role and screen bounds for each click. The virtual display and capture are disposable.

To check missing-file recovery, supply the [missing-file recipient receipt](../recipient-file-guidance-linux-20261128.json) as the fourth argument. The listener uses the main Queue Play button, reads the missing-file error, and stops the failed session. It removes the absent row, adds a generated WAV, approves the output, and exercises volume, Play, Pause, Seek, resume, Stop and Quit. Owner queries only read state and queue data.
