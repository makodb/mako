"""Run the pinned MongoDB 8.0.38 regression inventory by exact libtest name."""

from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).parent / "contract"))
import rust_units


if __name__ == "__main__":
    try:
        rust_units.run(sys.argv[1:], path=Path(__file__).with_suffix(".txt"), threads=2)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
