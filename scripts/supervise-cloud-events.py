"""Private event tunnel supervisor, embedded in the CLI. EOF means the role stopped."""
import http.client
import ipaddress
import json
import os
from pathlib import Path
import select
import shlex
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


class Failure(Exception):
	pass


def health(file):
	# Never follow redirects, use a proxy or probe a non-loopback address.
	try:
		url = urlsplit(file.read_text().strip())
		if url.scheme != "http" or not ipaddress.ip_address(url.hostname).is_loopback:
			raise Failure("invalid tunnel health address")
		connection = http.client.HTTPConnection(url.hostname, url.port, timeout=1)
		try:
			connection.request("GET", "/health?details=true")
			response = connection.getresponse()
			if response.status == 200:
				return json.loads(response.read(262144))["components"]["control-plane"]
		finally:
			connection.close()
	except (OSError, http.client.HTTPException, KeyError, ValueError, TypeError):
		pass
	return {}


def watch(child, root):
	last = None
	deadline = time.monotonic() + 45
	while not select.select([sys.stdin], [], [], 0.3)[0]:
		upstream = health(root / "health.url")
		details = upstream.get("details", {})
		if details.get("http_status") in (401, 403):
			raise Failure("tunnel upstream rejected runtime key (401/403); check expiry and tunnel permissions")
		if child.poll() is not None:
			raise Failure("tunnel exited; check tunnel_client, tunnel_id and bridge installation")
		status = root / "stream"
		stream = status.read_text() if status.exists() else "pending"
		if stream == "unauthorized":
			raise Failure("bridge stream unauthorized; check private reader credential and audience")
		connected = upstream.get("status") == "ok" and bool(details.get("last_success"))
		active = stream in ("waiting", "receiving")
		current = (active, stream == "receiving", connected)
		if current != last:
			auth = "authorized" if active else "unavailable"
			collector = "recent events" if current[1] else "no recent events"
			poll = "connected" if connected else "unconfirmed"
			print(f"bridge stream {auth}, collector: {collector}, tunnel upstream {poll}, delivery unverified",
				file=sys.stderr, flush=True)
			last = current
		if active and connected:
			deadline = time.monotonic() + 45
		elif time.monotonic() > deadline:
			raise Failure("tunnel upstream unavailable" if active else "event stream unavailable; check the API and bridge")


def ready(server, reader):
	url = urlsplit(server)
	connection = http.client.HTTPConnection(url.hostname, url.port, timeout=3)
	try:
		connection.request("GET", "/health/ready")
		response = connection.getresponse()
		if response.status != 200 or json.loads(response.read(4096)).get("status") != "ready":
			raise Failure("ingest-api is not ready; check the journal writer")
		connection.request("HEAD", "/health/reader", headers={
			"Authorization": "Bearer " + Path(reader).read_text().strip()})
		response = connection.getresponse()
		if response.status not in (200, 204):
			raise Failure("bridge stream unauthorized; check the private reader credential")
	except (OSError, http.client.HTTPException):
		raise Failure("cannot reach local ingest-api readiness checks") from None
	finally:
		connection.close()
	print("ingest-api ready, reader verified", file=sys.stderr, flush=True)


def run(root):
	server, reader, client, key, tunnel, script = sys.argv[1:]
	ready(server, reader)
	if not Path(script).is_file():
		raise Failure("missing scripts/edd-cloud-events.py beside role configuration")
	# tunnel-client owns the stdio child. Use a fixed command without profile
	# parsing or interpolation of paths in the client's comma-separated flags.
	wrapper = root / "bridge"
	command = [sys.executable, "-u", script, "--server", server, "--token-file", reader,
		"--role-status", str(root / "stream")]
	wrapper.write_text("#!/bin/sh\ncd " + shlex.quote(os.getcwd()) + " || exit 1\nexec " + shlex.join(command) + "\n")
	wrapper.chmod(0o700)
	args = [client, "run", "--control-plane.tunnel-id", tunnel,
		"--control-plane.api-key", "file:" + key, "--mcp.command", "command=./bridge",
		"--health.listen-addr", "127.0.0.1:0", "--health.url-file", str(root / "health.url")]
	# No inherited control-plane credentials, proxy or profile overrides.
	child = subprocess.Popen(args, cwd=root, start_new_session=True,
		env={"PATH": os.defpath, "HOME": str(root)}, stdin=subprocess.DEVNULL,
		stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
	try:
		watch(child, root)
	finally:
		# Never use a shared pid file. Only this child's new process group is ours.
		try:
			os.killpg(child.pid, signal.SIGTERM)
			child.wait(timeout=5)
		except subprocess.TimeoutExpired:
			os.killpg(child.pid, signal.SIGKILL)
		except ProcessLookupError:
			pass
		child.wait()


if __name__ == "__main__":
	os.umask(0o077)
	try:
		with tempfile.TemporaryDirectory() as directory:
			run(Path(directory))
	except Failure as error:
		sys.exit(str(error))
	except Exception:
		sys.exit("cannot supervise cloud-events; check runtime executable and local health configuration")
