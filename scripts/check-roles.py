"""Owned loopback smoke test. Build eddington first and pass its binary path."""
from contextlib import contextmanager
from http.client import HTTPConnection
from pathlib import Path
from tempfile import TemporaryDirectory
import re
import signal
import socket
import subprocess
import sys
import time


def port():
	with socket.socket() as listener:
		listener.bind(("127.0.0.1", 0))
		return listener.getsockname()[1]


def read(child, address, path):
	deadline = time.monotonic() + 12
	while time.monotonic() < deadline and child.poll() is None:
		client = HTTPConnection("127.0.0.1", address, timeout=1)
		try:
			client.request("GET", path)
			response = client.getresponse()
			if response.status == 200:
				return response.read()
		except OSError:
			pass
		finally:
			client.close()
		time.sleep(.05)
	raise RuntimeError(f"{path} did not become ready")


def closed(address):
	with socket.socket() as client:
		assert client.connect_ex(("127.0.0.1", address)) != 0, "listener survived shutdown"


@contextmanager
def running(directory, *args):
	with subprocess.Popen([binary, *args], cwd=directory, env={}) as child:
		try:
			yield child
			child.send_signal(signal.SIGTERM)
			assert child.wait(timeout=12) == 0
		finally:
			if child.poll() is None:
				child.kill()


def check(root):
	for name in ["collector", "reader"]:
		(root / name).write_text(name * 8)
		(root / name).chmod(0o600)
	api, ui, other = port(), port(), port()
	settings = f"""[edd-ingest-api]
bind = "127.0.0.1:{api}"
data_dir = "data"
token_file = "collector"
reader_token_file = "reader"
collector_id = "synthetic"
[edd-ui]
bind = "127.0.0.1:{ui}"
upstream = "http://127.0.0.1:{api}"
[roles]
default = "laptop"
[roles.laptop]
components = ["ingest-api", "ui"]
"""
	(root / "eddington.toml").write_text(settings)
	(root / "host.toml").write_text(settings.replace('["ingest-api", "ui"]',
		f'["ingest-api"]\napi_bind = "127.0.0.1:{other}"'))
	for args in [("run", "laptop"), ()]:
		with running(root, *args) as child:
			live = read(child, api, "/health/live")
			script = re.search(rb'src="(/next/\w+/app\.js)"', read(child, ui, "/"))
			assert len(read(child, ui, script[1].decode())) > 10000
			assert read(child, ui, "/health/live") == live
		closed(api)
		closed(ui)
	with running(root, "run", "laptop", "--config", "host.toml") as child:
		read(child, other, "/health/live")
		closed(api)
		closed(ui)
	closed(other)
	for busy, sibling in [(ui, api), (api, ui)]:
		with socket.socket() as listener:
			listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
			listener.bind(("127.0.0.1", busy))
			listener.listen()
			result = subprocess.run([binary, "run", "laptop"], cwd=root, env={},
				timeout=15, capture_output=True)
			assert result.returncode != 0 and b"stopped" in result.stderr
			closed(sibling)


if __name__ == "__main__":
	binary = Path(sys.argv[1]).resolve(strict=True)
	with TemporaryDirectory() as directory:
		check(Path(directory))
	print("Role lifecycle checks passed")
