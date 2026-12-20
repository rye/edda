"""Offline contract tests for catalog comparison and tunnel separation."""
import importlib.util
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from types import SimpleNamespace
import unittest


scripts = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check", scripts / "check-mcp-catalog.py")
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


class Catalog(unittest.TestCase):
	def test_discovery_follows_cursors_without_invoking_tools(self):
		replies = [
			{"id": 1, "result": {}},
			{"method": "notifications/message"},
			{"id": 2, "result": {"tools": [{"name": "alpha"}], "nextCursor": "more"}},
			{"id": 3, "result": {"tools": [{"name": "optional"}]}},
		]
		child = SimpleNamespace(stdin=io.StringIO(), stdout=map(json.dumps, replies))
		self.assertEqual(check.catalog(child), {"alpha", "optional"})
		requests = [json.loads(line) for line in child.stdin.getvalue().splitlines()]
		self.assertEqual([r["method"] for r in requests], [
			"initialize", "notifications/initialized", "tools/list", "tools/list",
		])
		self.assertEqual(requests[-1]["params"], {"cursor": "more"})

	def test_invalid_lists_are_not_parity(self):
		for values in ([], ["x", "x"], ["x", None], {"tools": []}):
			with self.assertRaises(ValueError):
				check.names(values)

	def test_requires_complete_evidence_for_running_child(self):
		listing = dict(ok=True, complete=True, partial=False, limited=False, tool_names=["alpha"])
		details = dict(child_state="running", evidence="same_child", tools_list=listing)
		health = {"components": {"mcp": {"details": details}}}
		self.assertEqual(check.discovered(health), {"alpha"})
		for key in ("ok", "complete", "partial", "limited"):
			listing[key] = not listing[key]
			with self.assertRaises(ValueError):
				check.discovered(health)
			listing[key] = not listing[key]
		details["child_state"] = "stopped"
		with self.assertRaises(ValueError):
			check.discovered(health)


class Tunnel(unittest.TestCase):
	def test_state_selection_and_commands(self):
		with tempfile.TemporaryDirectory(dir="/tmp") as folder:
			root = Path(folder)
			(root / "scripts").mkdir()
			entry = Path(shutil.copy(scripts / "full-mcp-tunnel.sh", root / "scripts"))
			for name, profile in [(".edda", "edda-full"), (".eddington", "edd-full")]:
				# Leave the old directory in place to test precedence.
				bin_dir = root / name / "bin"
				(bin_dir / "full-mcp").mkdir(parents=True)
				for path in (bin_dir / "full-mcp/eddington", bin_dir / "tunnel-client"):
					path.write_text('#!/bin/sh\necho "$0"\nprintf "%s\\n" "$@"\n')
					path.chmod(0o700)

				def run(action):
					result = subprocess.run(["sh", entry, action], check=True, capture_output=True, text=True)
					self.assertEqual("deprecated" in result.stderr, name == ".edda")
					return result.stdout.splitlines()

				for action, command in [("stdio", "mcp"), ("mcp-preflight", "mcp-preflight")]:
					args = run(action)
					self.assertEqual(Path(args[0]).resolve(), (bin_dir / "full-mcp/eddington").resolve())
					self.assertEqual(args[-4:], [command, "--", "--token-file", name + "/reader.token"])
				state = root / name / "cloud-tunnel"
				(state / "profiles").mkdir(parents=True)
				(state / "runtime.key").write_text("fixture-value")
				identifier = "tunnel_" + "2" * 32
				(state / "full.id").write_text(identifier)
				args = run("connect")
				self.assertEqual(args[args.index("--alias") + 1], profile)
				self.assertEqual(args[args.index("--profile") + 1], profile)
				self.assertNotIn("fixture-value", str(args))
				(state / "profiles/edd-events.yaml").write_text(f'tunnel_id: "{identifier}"')
				result = subprocess.run(["sh", entry, "connect"], capture_output=True, text=True)
				self.assertNotEqual(result.returncode, 0)
				self.assertIn("Refusing to share", result.stderr)

	def test_offline_and_journal_guards(self):
		with tempfile.TemporaryDirectory() as folder:
			root = Path(folder)
			(root / "scripts").mkdir()
			entry = Path(shutil.copy(scripts / "full-mcp-tunnel.sh", root / "scripts"))
			state = root / ".edda/cloud-tunnel"
			(state / "profiles").mkdir(parents=True)

			def refused(message):
				r = subprocess.run(["sh", entry, "connect"], capture_output=True, text=True)
				self.assertNotEqual(r.returncode, 0)
				self.assertIn(message, r.stderr)
				self.assertNotIn("fixture-value", r.stderr + r.stdout)

			refused("Runtime key")
			(state / "runtime.key").write_text("fixture-value")
			refused("Offline")
			(state / "full.id").write_text("invalid")
			refused("Expected one tunnel ID")
			identifier = "tunnel_" + "1" * 32
			(state / "full.id").write_text(identifier)
			(state / "profiles/edda-events.yaml").write_text(f'tunnel_id: "{identifier}"')
			refused("Refusing to share")
			(state / "rotate-required.sha256").touch()
			refused("revoked")


if __name__ == "__main__":
	unittest.main()
