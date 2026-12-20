#!/usr/bin/env python3
"""Isolated contract/security tests; never contacts the live server or ChatGPT."""
import base64
import hashlib
import hmac
import importlib.util
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("cloud_events", Path(__file__).with_name("edd-cloud-events.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
SECRET = "whsec_" + base64.b64encode(b"synthetic-test-key-never-live-1234").decode()


def event(sequence=11, kind="Touchdown", **overrides):
    return {"type": "event", "event": {"id": f"source-{sequence}", "sequence": sequence,
            "kind": kind, "observed_at": "2026-10-25T06:02:05Z", "received_at_unix": 1792908125,
            "replay": False, "payload": {"event": kind, "private_text": "DO NOT FORWARD"}, **overrides}}


class Contract(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.sent = []
        self.status_code = 204
        self.bridge = module.Bridge(self.temp.name, self.send)
        self.bridge.message({"type": "ready", "schema_version": 1, "live_only": True, "latest_sequence": 10})
        self.params = {"name": module.NAME, "arguments": {"types": ["Touchdown", "Disembark"]},
                       "delivery": {"mode": "webhook", "url": "https://callback.example/test", "secret": SECRET}}

    def tearDown(self):
        self.bridge.db.close()
        self.temp.cleanup()

    def send(self, subscription, body, event_id):
        payload = json.loads(body)
        self.sent.append((dict(subscription), body, event_id))
        if payload.get("type") == "verification":
            return 200, json.dumps({"challenge": payload["challenge"]}).encode()
        return self.status_code, b""

    def test_discovery_and_status_do_not_expose_credentials(self):
        def call(method, **params):
            return self.bridge.rpc({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        self.assertEqual(call("server/discover")["supportedVersions"], ["2026-07-28"])
        self.assertIn("events", call("server/discover")["capabilities"])
        self.assertEqual(call("events/list")["events"][0]["name"], module.NAME)
        self.bridge.subscribe(self.params)
        status = call("tools/call", name="get_event_bridge_status", arguments={})
        self.assertNotIn(SECRET, json.dumps(status))
        self.assertNotIn("callback.example", json.dumps(status))

    def test_filtered_one_event_delivery_and_no_raw_payload(self):
        self.bridge.subscribe(self.params)
        self.bridge.message(event(10))  # watermark
        self.bridge.message(event(11, "Music"))  # filter
        self.bridge.message(event(12, replay=True))
        self.bridge.message(event(13))
        self.bridge.message(event(13))  # duplicate
        self.bridge.message(event(14, "Disembark"))  # max_events=1
        self.assertTrue(self.bridge.deliver_one())
        self.assertFalse(self.bridge.deliver_one())
        delivered = json.loads(self.sent[-1][1])
        self.assertEqual(delivered["eventId"], "evt_source-13")
        self.assertEqual(delivered["data"]["kind"], "Touchdown")
        self.assertNotIn("DO NOT FORWARD", self.sent[-1][1].decode())
        self.assertNotIn("type", delivered)
        self.assertEqual(self.bridge.status()["subscriptions"][0]["delivered"], 1)

    def test_ongoing_delivery_exceeds_old_limit_and_survives_refresh(self):
        self.params["arguments"]["max_events"] = None
        self.bridge.subscribe(self.params)
        for sequence in range(11, 36):
            self.bridge.message(event(sequence))
            self.bridge.deliver_one()
        self.bridge.subscribe(self.params)
        self.bridge.message(event(36))
        self.bridge.deliver_one()
        status = self.bridge.status()["subscriptions"][0]
        self.assertIsNone(status["arguments"]["max_events"])
        self.assertEqual((status["captured"], status["delivered"]), (26, 26))

    def test_ongoing_backlog_is_bounded_and_drops_are_reported(self):
        self.params["arguments"]["max_events"] = None
        self.bridge.subscribe(self.params)
        for sequence in range(11, 11 + module.MAX_PENDING_PER_SUBSCRIPTION + 3):
            self.bridge.message(event(sequence))
        status = self.bridge.status()
        self.assertEqual(status["pending_deliveries"], module.MAX_PENDING_PER_SUBSCRIPTION)
        self.assertEqual(status["subscriptions"][0]["backlog_dropped"], 3)

    def test_slow_webhook_does_not_block_journal_ingestion(self):
        self.params["arguments"]["max_events"] = None
        self.bridge.subscribe(self.params)
        self.bridge.message(event())
        started, release, ingested = threading.Event(), threading.Event(), threading.Event()
        def slow_send(*args):
            started.set()
            release.wait(3)
            return 204, b""
        self.bridge.sender = slow_send
        worker = threading.Thread(target=self.bridge.deliver_one)
        worker.start()
        self.assertTrue(started.wait(1))
        def ingest():
            self.bridge.message(event(12))
            ingested.set()
        reader = threading.Thread(target=ingest)
        reader.start()
        try:
            self.assertTrue(ingested.wait(1), "Journal ingestion blocked on webhook network I/O")
        finally:
            release.set()
            worker.join(3)
            reader.join(3)

    def arm_return(self, at=100, **targets):
        with patch.object(module.time, "time", return_value=at):
            return self.bridge.set_objective({"description": "Return to Example Port", **targets})["objective"]

    def docking(self, sequence, when, address=18446744073709551615, market=9007199254740993,
                station="Example Port", system="Example System", **overrides):
        return event(sequence, "Docked", observed_at=module.iso(when),
                     payload={"event": "Docked", "StationName": station, "StarSystem": system,
                              "SystemAddress": address, "MarketID": market}, **overrides)

    def test_objective_uses_exact_ids_and_fresh_revision_across_restart(self):
        targets = {"target_station": "Example Port", "target_system": "Example System",
                   "target_system_address": "18446744073709551615", "target_market_id": "9007199254740993"}
        first = self.arm_return(**targets)
        self.bridge.remember_note({"note": "Keep my return trip in context."})
        self.params["arguments"] = {"types": ["FSDJump", "Docked"], "max_events": None}
        self.bridge.subscribe(self.params)
        self.bridge.message(event(11, "FSDJump", payload={"event": "FSDJump", "StarSystem": "Example System"}))
        self.bridge.deliver_one()
        snapshot = json.loads(self.sent[-1][1])["data"]["context"]
        self.assertEqual(snapshot["objective"]["status"], "active")
        self.assertEqual(snapshot["location"]["system"], "Example System")
        old_docking = self.docking(12, 101)
        self.bridge.message(old_docking)
        self.assertEqual(self.bridge.companion_context()["objective"]["status"], "completed")

        # Re-arm with a second handle, just like a terminal CLI while the bridge runs.
        listener = self.bridge
        self.bridge = module.Bridge(self.temp.name, self.send)
        try:
            second = self.arm_return(105, **targets)
        finally:
            self.bridge.db.close()
            self.bridge = listener
        self.assertNotEqual(first["revision"], second["revision"])
        self.assertEqual(second["after_sequence"], 12)
        self.bridge.db.close()
        self.bridge = module.Bridge(self.temp.name, self.send)
        self.bridge.message({"type": "ready", "schema_version": 1, "live_only": True, "latest_sequence": 12})
        self.bridge.message(old_docking)
        self.bridge.message(self.docking(13, 108, replay=True))
        self.bridge.message(self.docking(14, 101))  # Old source observation, new sequence.
        self.bridge.message(self.docking(15, 105))   # Same second is not provably after activation.
        self.bridge.message(self.docking(16, 109, market=9007199254740992))  # Same display names.
        self.bridge.message(self.docking(17, 110, address=18446744073709551614))
        self.bridge.message(self.docking(18, 111, market=None))
        self.assertEqual(self.bridge.companion_context()["objective"], second)
        fresh = self.docking(19, 112, station="Changed display name")
        self.bridge.message(fresh)
        self.bridge.message(fresh)
        self.bridge.message(self.docking(20, 113))
        context = self.bridge.companion_context()
        self.assertEqual(context["objective"]["status"], "completed")
        self.assertEqual(context["objective"]["completion_evidence"],
                         {"kind": "Docked", "sequence": 19, "event_id": "source-19",
                          "observed_at": module.iso(112), "objective_revision": second["revision"],
                          "system_address": "18446744073709551615", "market_id": "9007199254740993"})
        self.assertEqual(context["notes"][0]["text"], "Keep my return trip in context.")
        self.assertEqual(snapshot["objective"]["status"], "active")

    def test_name_only_docking_is_unconfirmed_and_does_not_auto_resolve(self):
        self.arm_return(target_station="Example Port", target_system="Example System")
        self.bridge.message(self.docking(11, 101, system="Other system"))
        self.assertIsNone(self.bridge.companion_context()["objective"]["unconfirmed_docking"])
        self.bridge.message(self.docking(12, 102, station="EXAMPLE PORT"))
        objective = self.bridge.companion_context()["objective"]
        self.assertEqual(objective["target_identity"], "name_only")
        self.assertEqual(objective["status"], "active")
        self.assertIsNone(objective["completion_evidence"])
        self.assertEqual(objective["unconfirmed_docking"]["market_id"], "9007199254740993")

    def test_invalid_target_ids_do_not_replace_objective(self):
        before = self.arm_return(target_station="Example Port")
        for targets in ({"target_market_id": "42"},
                        {"target_system_address": "42", "target_market_id": 9007199254740993},
                        {"target_system_address": "18446744073709551616", "target_market_id": "3"},
                        {"target_system_address": "2", "target_market_id": "3e5"}):
            with self.subTest(targets=targets), self.assertRaises(module.RpcError):
                self.arm_return(**targets)
        self.assertEqual(self.bridge.companion_context()["objective"], before)

    def test_legacy_active_objective_does_not_complete_until_rearmed(self):
        context = self.bridge.companion_context()
        context["objective"] = {"description": "Legacy return", "target_station": "Example Port",
                                "target_system": "Example System", "status": "active",
                                "set_at": module.iso(100), "completion_evidence": None}
        with self.bridge.db:
            self.bridge.save_context(context)
        self.bridge.message(self.docking(11, 101))
        self.assertEqual(self.bridge.companion_context()["objective"], context["objective"])

    def test_clear_active_objective_survives_restart_and_later_dockings(self):
        def call(method, **params):
            return self.bridge.rpc({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})

        tools = call("tools/list")["tools"]
        self.assertIn("clear_companion_objective", [tool["name"] for tool in tools])
        with self.assertRaises(module.RpcError):
            call("tools/call", name="clear_companion_objective", arguments={"force": True})

        targets = {"target_system_address": "18446744073709551615", "target_market_id": "9007199254740993"}
        first = self.arm_return(**targets)
        self.bridge.remember_note({"note": "Keep this note."})
        self.params["arguments"] = {"types": ["Docked"], "max_events": None}
        subscription = self.bridge.subscribe(self.params)["id"]
        self.bridge.message(event(11, "FSDJump", payload={"event": "FSDJump", "StarSystem": "Example System"}))
        before = self.bridge.companion_context()

        cleared = call("tools/call", name="clear_companion_objective", arguments={})["structuredContent"]
        self.assertEqual(cleared, {**before, "objective": None})
        self.assertEqual(call("tools/call", name="clear_companion_objective")["structuredContent"], cleared)
        self.assertFalse(self.bridge.deliver_one())

        self.bridge.db.close()
        self.bridge = module.Bridge(self.temp.name, self.send)
        self.assertEqual(self.bridge.companion_context(), cleared)
        self.bridge.message({"type": "ready", "schema_version": 1, "live_only": True, "latest_sequence": 11})
        self.bridge.message(self.docking(12, 101, replay=True))
        self.assertFalse(self.bridge.deliver_one())
        self.bridge.message(self.docking(13, 102))
        self.assertTrue(self.bridge.deliver_one())
        delivered = json.loads(self.sent[-1][1])
        self.assertEqual(self.sent[-1][0]["id"], subscription)
        self.assertIsNone(delivered["data"]["context"]["objective"])
        self.assertEqual(delivered["data"]["context"]["notes"], before["notes"])

        second = self.arm_return(105, **targets)
        self.assertNotEqual(second["revision"], first["revision"])
        self.bridge.message(self.docking(14, 102))  # Old observation on a new source sequence.
        self.assertEqual(self.bridge.companion_context()["objective"]["status"], "active")
        self.bridge.message(self.docking(15, 106))
        completed = self.bridge.companion_context()
        self.assertEqual(completed["objective"]["status"], "completed")
        self.assertEqual(completed["objective"]["completion_evidence"]["objective_revision"], second["revision"])
        self.assertEqual(call("tools/call", name="clear_companion_objective")["structuredContent"], completed)

    def test_restart_preserves_subscription_and_pending_delivery(self):
        self.bridge.subscribe(self.params)
        self.bridge.message(event())
        self.bridge.db.close()
        self.bridge = module.Bridge(self.temp.name, self.send)
        self.assertTrue(self.bridge.deliver_one())
        self.assertEqual(self.bridge.status()["subscriptions"][0]["delivered"], 1)

    def test_delivery_evidence_survives_rearm_and_restart_without_credentials(self):
        self.bridge.subscribe(self.params)
        self.bridge.message(event())
        self.bridge.deliver_one()
        self.bridge.unsubscribe(self.params)
        self.bridge.subscribe(self.params)
        self.bridge.db.close()
        self.bridge = module.Bridge(self.temp.name, self.send)
        status = self.bridge.status()
        receipt = status["recent_deliveries"][0]
        self.assertEqual(receipt["event"]["data"]["kind"], "Touchdown")
        self.assertEqual(receipt["event"]["data"]["sequence"], 11)
        self.assertEqual(receipt["event"]["data"]["observed_at"], "2026-10-25T06:02:05Z")
        self.assertEqual((receipt["state"], receipt["http_status"], receipt["attempts"]), ("accepted", 204, 1))
        self.assertEqual(status["subscriptions"][0]["captured"], 0)
        for withheld in (SECRET, "callback.example", "DO NOT FORWARD"):
            self.assertNotIn(withheld, json.dumps(status))

    def test_cancelled_history_is_bounded_without_further_deliveries(self):
        self.bridge.db.executemany("INSERT INTO delivery_evidence(subscription_id,event_id,event,captured_at,state) VALUES('test',?,'{}',?,'cancelled')",
                                   [(str(n), n) for n in range(125)])
        self.bridge.db.commit()
        self.assertFalse(self.bridge.deliver_one())
        self.assertEqual(self.bridge.db.execute("SELECT COUNT(*) FROM delivery_evidence").fetchone()[0], 100)

    def test_refresh_is_idempotent_and_rotates_secret(self):
        # Protocol name and SQLite subscription ID recorded by the previous server.
        self.params["name"] = "edda.journal_event"
        first = self.bridge.subscribe(self.params)
        self.assertEqual(first["id"], "sub_23d2030399360880d773531cbb09dbea35e6f154")
        self.bridge.db.close()
        self.bridge = module.Bridge(self.temp.name, self.send)
        self.bridge.message({"type": "ready", "schema_version": 1, "live_only": True, "latest_sequence": 10})
        self.params["arguments"]["types"].reverse()
        replacement = "whsec_" + base64.b64encode(b"another-synthetic-secret-key-1234").decode()
        self.params["delivery"]["secret"] = replacement
        self.assertEqual(first["id"], self.bridge.subscribe(self.params)["id"])
        self.assertEqual(len(self.bridge.status()["subscriptions"]), 1)
        self.bridge.message(event())
        self.bridge.deliver_one()
        sub, body, event_id = self.sent[-1]
        self.assertEqual(sub["old_secret"], SECRET)
        headers = module.signed_headers(sub, body, event_id)
        self.assertEqual(len(headers["webhook-signature"].split()), 2)

    def test_unsubscribe_is_idempotent_and_cancels_pending(self):
        self.bridge.subscribe(self.params)
        self.bridge.message(event())
        self.bridge.unsubscribe(self.params)
        self.bridge.unsubscribe(self.params)
        self.assertFalse(self.bridge.deliver_one())
        self.assertEqual(self.bridge.status()["subscriptions"], [])
        self.assertEqual(self.bridge.status()["recent_deliveries"][0]["state"], "cancelled")

    def test_failed_verification_never_activates(self):
        self.bridge.sender = lambda *args: (200, b'{"challenge":"wrong"}')
        with self.assertRaises(module.RpcError) as raised:
            self.bridge.subscribe(self.params)
        self.assertEqual(raised.exception.code, -32015)
        self.assertEqual(self.bridge.status()["subscriptions"], [])

    def test_expiration_and_ttl(self):
        self.params["ttlMs"] = 30000
        self.bridge.subscribe(self.params)
        row = self.bridge.db.execute("SELECT expires FROM subscriptions").fetchone()
        self.assertLessEqual(row[0] - time.time(), 30)
        self.bridge.message(event())
        self.bridge.db.execute("UPDATE subscriptions SET expires=0")
        self.bridge.db.commit()
        self.assertFalse(self.bridge.deliver_one())
        self.assertEqual(self.bridge.status()["pending_deliveries"], 0)

    def test_transient_retry_preserves_event_id_and_exact_body(self):
        self.bridge.subscribe(self.params)
        self.bridge.message(event())
        self.status_code = 503
        self.bridge.deliver_one()
        first = self.sent[-1]
        self.bridge.db.execute("UPDATE outbox SET due=0")
        self.bridge.db.commit()
        self.status_code = 204
        self.bridge.deliver_one()
        self.assertEqual(first[1:], self.sent[-1][1:])

    def test_terminal_errors_do_not_retry(self):
        for status in (410, 413):
            with self.subTest(status=status):
                self.bridge.subscribe(self.params)
                self.bridge.message(event(self.bridge.latest_sequence + 1))
                self.status_code = status
                self.bridge.deliver_one()
                self.assertFalse(self.bridge.deliver_one())

    def test_reject_disconnected_stream_and_replay_cursor(self):
        self.bridge.connected = False
        with self.assertRaises(module.RpcError):
            self.bridge.subscribe(self.params)
        self.bridge.connected = True
        self.params["cursor"] = "historical"
        with self.assertRaises(module.RpcError):
            self.bridge.subscribe(self.params)

    def test_invalid_envelopes_and_filters(self):
        for request in ([], {}, {"jsonrpc": "1.0", "method": "events/list"}):
            with self.assertRaises(module.RpcError):
                self.bridge.rpc(request)
        for types in ([], ["Bad name"], ["*"]):
            self.params["arguments"]["types"] = types
            with self.assertRaises(module.RpcError):
                self.bridge.subscribe(self.params)


class Security(unittest.TestCase):
    def test_standard_webhooks_signature(self):
        body = b'{"value":1}'
        headers = module.signed_headers({"id": "sub_test", "secret": SECRET}, body, "evt_test", 1234)
        expected = base64.b64encode(hmac.new(base64.b64decode(SECRET[6:]), b'evt_test.1234.{"value":1}', hashlib.sha256).digest()).decode()
        self.assertEqual(headers["webhook-signature"], "v1," + expected)

    def test_unsafe_urls_and_signing_keys(self):
        for url in ("http://example.com", "https://user:pass@example.com", "https://example.com:8443/", "https://example.com/#fragment", "https://example.com/\r\ninjected"):
            with self.assertRaises(module.RpcError):
                module.callback_target(url)
        for secret in ("secret", "whsec_bad", "whsec_" + base64.b64encode(b"short").decode()):
            with self.assertRaises(module.RpcError):
                module.signing_key(secret)

    def test_private_and_mixed_dns_are_blocked(self):
        for addresses in (("127.0.0.1",), ("10.1.2.3",), ("::1",), ("169.254.169.254",), ("8.8.8.8", "192.168.1.1")):
            answers = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", (ip, 443)) for ip in addresses]
            with patch.object(module.socket, "getaddrinfo", return_value=answers):
                with self.assertRaises(module.RpcError):
                    module.public_addresses("callback.example")


def live_check():
    """Read-only handshake and connection check against the existing Eddington feed."""
    with tempfile.TemporaryDirectory() as state:
        child = subprocess.Popen(
            [sys.executable, "-u", str(Path(__file__).with_name("edd-cloud-events.py")), "--state-dir", state],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        def call(method, params=None):
            child.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}}) + "\n")
            child.stdin.flush()
            return json.loads(child.stdout.readline())["result"]
        try:
            assert "events" in call("server/discover")["capabilities"]
            assert call("events/list")["events"][0]["name"] == module.NAME
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                status = call("tools/call", {"name": "get_event_bridge_status", "arguments": {}})["structuredContent"]
                if status["stream_connected"]:
                    print(json.dumps({"live_check": "passed", "latest_sequence": status["latest_sequence"],
                                      "subscriptions": len(status["subscriptions"]), "webhook_delivery_tested": False}))
                    return
                time.sleep(0.25)
            raise RuntimeError("Live stream did not connect within eight seconds")
        finally:
            child.terminate()
            child.communicate(timeout=3)


if __name__ == "__main__":
    if sys.argv[1:] == ["--live"]:
        live_check()
    else:
        unittest.main(verbosity=2)
