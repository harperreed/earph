# ABOUTME: Stage release files on the destination filesystem for atomic publication.
# ABOUTME: Let the workspace supervisor reclaim compiler output and unpublished packages on interruption.
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile

from test_workspace import REPO, check_disk, configured_base


def stage_base(destination):
    """Prefer the configured workspace and keep the final hard link on one device."""
    check_disk(destination)
    preferred = configured_base(REPO)
    ancestor = preferred
    while not ancestor.exists():
        ancestor = ancestor.parent
    if ancestor.stat().st_dev == destination.stat().st_dev:
        return preferred
    assignment = shlex.quote(f"EARPH_TEST_TMP_BASE={destination}")
    cleaner = shlex.quote(str(REPO / "scripts/clean-test-artifacts"))
    print(f"Cross-device package staging. Inspect interrupted runs with: env {assignment} {cleaner}",
          file=sys.stderr, flush=True)
    return destination


def package_stage(output):
    """Return a scoped staging directory on the same device as the final hard link."""
    destination = output.parent.resolve()
    base = stage_base(destination)
    work = os.environ.get("EARPH_TEST_WORK_ROOT")
    if not work or Path(work).stat().st_dev != destination.stat().st_dev:
        launcher = Path(__file__).resolve().with_name("test-workspace")
        env = dict(os.environ, EARPH_TEST_TMP_BASE=str(base))
        os.execve(launcher, [str(launcher), "--", sys.executable, *sys.argv], env)
    return tempfile.TemporaryDirectory(dir=work)


if __name__ == "__main__":
    # The Node SDK producer uses the same device and cleanup rules as the Python packagers.
    try:
        print(json.dumps(str(stage_base(Path(sys.argv[1]).resolve()))))
    except (OSError, ValueError) as error:
        sys.exit(f"package stage: {error}")
