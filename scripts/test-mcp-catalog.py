"""Offline contract tests for catalog comparison."""
import importlib.util
import io
import json
from pathlib import Path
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


if __name__ == "__main__":
	unittest.main()
