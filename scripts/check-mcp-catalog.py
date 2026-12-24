#!/usr/bin/env python3
"""List the configured stdio tools and optionally compare remote names."""
import argparse
import json
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile


def names(values):
	if not isinstance(values, list) or not values or not all(
		isinstance(v, str) and re.fullmatch(r"[a-zA-Z0-9_.-]+", v) for v in values
	):
		raise ValueError("Expected a nonempty array of tool names")
	if len(set(values)) != len(values):
		raise ValueError("Duplicate tool name")
	return set(values)


def discovered(health):
	"""Require complete evidence from the current stdio child."""
	mcp = health["components"]["mcp"]["details"]
	listing = mcp["tools_list"]
	if (mcp["child_state"] != "running" or mcp["evidence"] != "same_child"
		or not listing["ok"] or not listing["complete"] or listing["partial"] or listing["limited"]):
		raise ValueError("Incomplete remote discovery")
	return names(listing["tool_names"])


def catalog(child):
	def send(method, params, number=None):
		message = {"jsonrpc": "2.0", "method": method, "params": params}
		if number is not None:
			message["id"] = number
		child.stdin.write(json.dumps(message) + "\n")
		child.stdin.flush()
		if number is not None:
			for line in child.stdout:
				reply = json.loads(line)
				if "id" not in reply and "method" in reply:
					continue
				if reply.get("id") != number or "result" not in reply:
					break
				return reply["result"]
			raise ValueError("MCP request failed")

	send("initialize", {
		"protocolVersion": "2025-11-25", "capabilities": {},
		"clientInfo": {"name": "catalog-check", "version": "1"},
	}, 1)
	send("notifications/initialized", {})
	found = []
	params = {}
	for number in range(2, 102):
		page = send("tools/list", params, number)
		found.extend(tool["name"] for tool in page["tools"])
		if not page.get("nextCursor"):
			return names(found)
		params = {"cursor": page["nextCursor"]}
	raise ValueError("Too many pages")


def timeout(*_):
	raise TimeoutError()


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--eddington", default="eddington", help="executable to start")
	source = parser.add_mutually_exclusive_group()
	source.add_argument("--compare", type=Path, help="JSON array of remote tool names")
	source.add_argument("--health", action="store_true", help="read detailed tunnel health from stdin")
	args = parser.parse_args()
	signal.signal(signal.SIGALRM, timeout)
	signal.alarm(30)
	try:
		# A temporary state directory lists the event tools without touching subscriptions.
		with tempfile.TemporaryDirectory() as state, subprocess.Popen(
			[args.eddington, "--workspace", str(Path(__file__).resolve().parent.parent),
				"mcp", "--", "--event-state-dir", state],
			stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
			text=True,
		) as child:
			try:
				local = catalog(child)
			finally:
				child.kill()
	except (OSError, ValueError, KeyError, TypeError, AttributeError):
		raise SystemExit("MCP offline or invalid discovery. Check the build and reader setup.")
	finally:
		signal.alarm(0)
	print(json.dumps(sorted(local)))
	if args.compare or args.health:
		try:
			remote = discovered(json.load(sys.stdin)) if args.health else names(json.loads(args.compare.read_text()))
		except (OSError, ValueError, KeyError, TypeError):
			raise SystemExit("Missing or incomplete discovery. Refresh the connector and retry.")
		if local != remote:
			print("Missing remotely", sorted(local - remote))
			print("Only remote", sorted(remote - local))
			raise SystemExit(1)
		print(f"Identical catalog of {len(local)} tool names.")


if __name__ == "__main__":
	main()
