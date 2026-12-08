# ABOUTME: Stage release files on the destination filesystem for atomic publication.
# ABOUTME: Let the workspace supervisor reclaim compiler output and unpublished packages on interruption.
import os
from pathlib import Path
import sys
import tempfile


def package_stage(output):
    """Return a scoped staging directory on the same device as the final hard link."""
    destination = output.parent.resolve()
    work = os.environ.get("EARPH_TEST_WORK_ROOT")
    if not work or Path(work).stat().st_dev != destination.stat().st_dev:
        launcher = Path(__file__).resolve().with_name("test-workspace")
        env = dict(os.environ, EARPH_TEST_TMP_BASE=str(destination))
        os.execve(launcher, [str(launcher), "--", sys.executable, *sys.argv], env)
    return tempfile.TemporaryDirectory(dir=work)
