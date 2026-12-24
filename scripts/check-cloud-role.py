"""Exercise the Mac role against its real API, dashboard and bridge with inert tunnels."""
import importlib.util
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("roles", HERE / "check-roles.py")
roles = importlib.util.module_from_spec(spec)
spec.loader.exec_module(roles)

# Use the real stdio launch contract and the control-plane fields reported by
# tunnel-client v0.0.18. The fixture never sends requests outside loopback.
FAKE = r'''#!/usr/bin/env python3
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys

def option(name):
	return sys.argv[sys.argv.index(name)+1]

root = Path(__file__).resolve().parent
key = option("--control-plane.api-key")
assert key.startswith("file:")
denied = Path(key[5:]).read_text().strip().startswith("revoked")
class Handler(http.server.BaseHTTPRequestHandler):
	def do_GET(self):
		assert self.path == "/health?details=true"
		self.send_response(200)
		self.end_headers()
		plane = {"status":"degraded","details":{"http_status":401}} if denied else {
			"status":"ok","details":{"last_success":"synthetic"}}
		self.wfile.write(json.dumps({"ready": True, "components":{"control-plane":plane}}).encode())

with http.server.HTTPServer(("127.0.0.1",0), Handler) as server:
	command = option("--mcp.command").removeprefix("command=")
	bridge = subprocess.Popen([command],stdin=subprocess.PIPE)
	tunnel = option("--control-plane.tunnel-id")
	(root/("started-"+tunnel)).write_text(str(os.getpid())+" "+str(bridge.pid))
	Path(option("--health.url-file")).write_text("http://127.0.0.1:"+str(server.server_port))
	server.serve_forever()
'''

# Stands in for the MCP server: it holds stdin like a stdio server would.
INERT_MCP = "#!/bin/sh\nexec cat >/dev/null\n"

def started(root):
	return sorted(root.glob("started-*"))

def stopped(root):
	pids = [int(pid) for file in started(root) for pid in file.read_text().split()]
	assert pids, "no tunnel started"
	for pid in pids:
		for _ in range(60):
			try:
				os.kill(pid, 0)
			except ProcessLookupError:
				break
			time.sleep(.05)
		else:
			raise AssertionError("owned process survived")

def check(root, command):
	api, ui = roles.port(), roles.port()
	while ui == api:
		ui = roles.port()
	(root / "scripts").mkdir()
	for name in ("edd-cloud-events.py", "state_root.py"):
		shutil.copy(HERE / name, root / "scripts")
	runtime = root / "runtime"
	runtime.write_text(FAKE.replace("#!/usr/bin/env python3", "#!" + sys.executable))
	runtime.chmod(0o700)
	mcp = root / "mcp"
	mcp.write_text(INERT_MCP)
	mcp.chmod(0o700)
	secrets = [name * 8 for name in ("reader", "collector", "tunnel", "revoked", "wrong")]
	for name in ("reader", "collector", "tunnel", "revoked", "wrong"):
		(root / name).write_text(name * 8)
		(root / name).chmod(0o600)
	settings = f"""[edd-ingest-api]
bind="127.0.0.1:{api}"
token_file="collector"
reader_token_file="reader"
collector_id="synthetic"
data_dir="data"
[edd-ui]
bind="127.0.0.1:{ui}"
upstream="http://127.0.0.1:{api}"
[roles.mac]
components=["ingest-api","ui","cloud-events","full-mcp"]
[roles.mac.full_mcp]
tunnel_id="tunnel_22222222222222222222222222222222"
runtime_key_file="tunnel"
tunnel_client="runtime"
mcp_executable="mcp"
[roles.mac.cloud_events]
tunnel_id="tunnel_11111111111111111111111111111111"
runtime_key_file="tunnel"
tunnel_client="runtime"
"""
	path = root / "eddington.toml"
	env = {"PATH": os.environ.get("PATH", os.defpath)}
	cwd = root
	if command[0] == "cargo":
		cwd = HERE.parent
		env.update({k: v for k, v in os.environ.items() if k in ("HOME", "CARGO_HOME", "RUSTUP_HOME", "CARGO_PROFILE_DEV_DEBUG", "CARGO_TARGET_DIR")})
		env["EDDINGTON_CONFIG"] = str(path)
	def check_output(log):
		assert not any(value in log for value in secrets)
		roles.closed(api)
		roles.closed(ui)
	def reject(config, reason):
		path.write_text(config)
		result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True, timeout=20)
		check_output(result.stderr)
		assert result.returncode and reason in result.stderr, reason
	reject(settings.replace('"tunnel"', '"missing"'), "missing or invalid tunnel runtime")
	reject(settings.replace("2" * 32, "1" * 32), "need separate tunnel IDs")
	reject(settings.replace('"cloud-events","full-mcp"', '"cloud-events"'), "select full-mcp and supply")
	for name in ("wrong", "collector"):
		reject(settings + f'reader_token_file="{name}"\n', "bridge authorization failed")
	reject(settings.replace('"tunnel"', '"reader"'), "must be independent")
	marker = root / "rotate-required.sha256"
	marker.write_text("synthetic")
	reject(settings, "runtime key was revoked")
	marker.unlink()
	with socket.socket() as busy:
		busy.bind(("127.0.0.1", ui))
		busy.listen()
		path.write_text(settings)
		result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, timeout=12)
		assert result.returncode and b"ui stopped" in result.stderr
		roles.closed(api)
		assert busy.getsockname()[1] == ui and not started(root)
	reject(settings.replace('"tunnel"', '"revoked"'), "upstream rejected runtime key")
	stopped(root)
	for file in started(root):
		file.unlink()
	# Only the full tunnel is rejected; the role stops the journal tunnel too.
	full_revoked = settings.replace('runtime_key_file="tunnel"\ntunnel_client="runtime"\nmcp_executable',
		'runtime_key_file="revoked"\ntunnel_client="runtime"\nmcp_executable')
	assert full_revoked != settings
	reject(full_revoked, "full-mcp tunnel upstream rejected runtime key")
	stopped(root)
	for file in started(root):
		file.unlink()
	path.write_text(settings)
	log = root / "log"
	with log.open("w") as output, subprocess.Popen(command, cwd=cwd, env=env, stderr=output, start_new_session=True) as child:
		try:
			roles.read(child, ui, "/health/live")
			for _ in range(160):
				if "no recent events, tunnel upstream connected" in log.read_text() or child.poll() is not None:
					break
				time.sleep(.05)
			assert "bridge stream authorized, collector: no recent events, tunnel upstream connected" in log.read_text()
			for _ in range(100):
				if "full-mcp: tunnel upstream connected" in log.read_text():
					break
				time.sleep(.05)
			assert "full-mcp: tunnel upstream connected" in log.read_text()
			journals = root / "journals"
			journals.mkdir()
			(journals / "Journal.2026-10-24T230000.01.log").write_text(
				'{"timestamp":"2026-10-24T23:00:00Z","event":"Bounty","TotalReward":1234}\n')
			collected = subprocess.run([*command[:-2], "collector", "--no-config", "--once",
				"--server", f"http://127.0.0.1:{api}", "--allow-insecure-http",
				"--collector-id", "synthetic", "--token-file", str(root / "collector"),
				"--journal-dir", str(journals), "--state-dir", str(root / "spool")],
				env=env, cwd=cwd, capture_output=True, timeout=20)
			assert collected.returncode == 0
			for _ in range(100):
				if "collector: recent events" in log.read_text():
					break
				time.sleep(.05)
			assert "collector: recent events" in log.read_text()
			os.killpg(child.pid, signal.SIGINT)
			assert child.wait(timeout=12) == 0
		finally:
			if child.poll() is None:
				child.kill()
	check_output(log.read_text())
	assert len(started(root)) == 2
	stopped(root)
	print("Cloud role checks passed")

if __name__ == "__main__":
	with tempfile.TemporaryDirectory() as directory:
		prefix = ["cargo", "run", "--"] if sys.argv[1] == "--cargo" else [str(Path(sys.argv[1]).resolve(strict=True))]
		check(Path(directory), [*prefix, "run", "mac"])
