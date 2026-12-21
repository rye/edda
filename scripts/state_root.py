"""Select a local state root without creating or moving it."""
from pathlib import Path
import sys


def state_root(base=Path(".")):
	current = base / ".eddington"
	old = base / ".edda"
	if not current.exists() and old.is_dir():
		print("warning: .edda/ is deprecated, use .eddington/", file=sys.stderr)
		return old
	return current
