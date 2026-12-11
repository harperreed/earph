# ABOUTME: Stage release files on the destination filesystem for atomic publication.
# ABOUTME: Let the workspace supervisor reclaim compiler output and unpublished packages on interruption.
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile

from active_test_workspace import active_workspace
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


def stage_workspace(destination):
    """Reuse a live workspace only when it can hard-link to the destination."""
    base = stage_base(destination)
    if active_workspace():
        work = Path(os.environ["EARPH_TEST_WORK_ROOT"])
        if work.stat().st_dev == destination.stat().st_dev:
            return base, work
    return base, None


def package_stage(output):
    """Return a scoped staging directory on the same device as the final hard link."""
    base, work = stage_workspace(output.parent.resolve())
    if work is None:
        launcher = Path(__file__).resolve().with_name("test-workspace")
        env = dict(os.environ, EARPH_TEST_TMP_BASE=str(base))
        os.execve(launcher, [str(launcher), "--", sys.executable, *sys.argv], env)
    return tempfile.TemporaryDirectory(dir=work)


if __name__ == "__main__":
    # The Node SDK producer uses the same device and cleanup rules as the Python packagers.
    try:
        base, work = stage_workspace(Path(sys.argv[1]).resolve())
        print(json.dumps({"base": str(base), "work": str(work) if work else None}))
    except (OSError, ValueError) as error:
        sys.exit(f"package stage: {error}")
