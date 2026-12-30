"""Share the loopback allocator with the Rust tests and native launcher."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "crates" / "mako-test-ports"))
from mako_test_ports import address, available_port, listener

__all__ = ["address", "available_port", "listener"]
