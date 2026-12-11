"""One bounded webhook queue for native and reader-path alert transitions."""
import http.client
import json
from pathlib import Path
import queue
import ssl
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

from observe_probe import read_regular, utc

ATTEMPTS = 3
TIMEOUT_S = 2
QUEUE_LIMIT = 64


def endpoint(settings):
    url = urlsplit(settings["url"])
    if (url.scheme not in ("http", "https") or not url.hostname or url.username is not None or url.fragment
            or settings.get("token_file") and url.scheme != "https"):
        raise ValueError("invalid webhook endpoint")
    return url, url.port


def post(settings, event):
    url, port = endpoint(settings)
    headers = {"Content-Type": "application/json", "Idempotency-Key": event["event_id"]}
    if settings.get("token_file"):
        token = read_regular(settings["token_file"], 4096, secret=True).decode().strip()
        if not token or any(ord(char) <= 32 or ord(char) >= 127 for char in token):
            raise ValueError("invalid webhook credential")
        headers["Authorization"] = f"Bearer {token}"
    if url.scheme == "https":
        context = ssl.create_default_context(cafile=settings.get("ca"))
        conn = http.client.HTTPSConnection(url.hostname, port, timeout=TIMEOUT_S, context=context)
    else:
        conn = http.client.HTTPConnection(url.hostname, port, timeout=TIMEOUT_S)
    target = url.path or "/"
    if url.query:
        target += "?" + url.query
    try:
        conn.request("POST", target, body=json.dumps(event).encode(), headers=headers)
        with conn.getresponse() as reply:
            return reply.status
    finally:
        conn.close()


def receipt(event, outcome, **fields):
    print(json.dumps({"kind": "alert_delivery", "utc": utc(), "event_id": event["event_id"],
                      "name": event["name"], "state": event["state"], "outcome": outcome} | fields),
          file=sys.stderr, flush=True)


class Delivery:
    def __init__(self, config):
        self.settings = {"url": config["alert_receiver"], "ca": config.get("alert_receiver_ca"),
                         "token_file": config.get("alert_receiver_token_file")}
        endpoint(self.settings)
        self.items = queue.Queue(maxsize=QUEUE_LIMIT)
        self.closed = threading.Event()
        self.worker = threading.Thread(target=self.deliver, daemon=True)
        self.worker.start()

    def submit(self, events):
        queued = []
        for event in events:
            if event["disposition"] != "notify":
                continue
            try:
                self.items.put_nowait(event)
                outcome = "queued"
            except queue.Full:
                outcome = "queue_full"
                receipt(event, outcome)
            queued.append({key: event[key] for key in ("event_id", "name", "state")} | {"outcome": outcome})
        return queued

    def deliver(self):
        while not self.closed.is_set() or not self.items.empty():
            try:
                event = self.items.get(timeout=.1)
            except queue.Empty:
                continue
            payload = json.dumps({"settings": self.settings, "event": event})
            for attempt in range(1, ATTEMPTS + 1):
                started = time.monotonic_ns()
                status = None
                try:
                    # Enforce a wall-clock budget across DNS, TLS and slow response headers.
                    result = subprocess.run([sys.executable, "-B", str(Path(__file__).resolve())],
                                            input=payload, text=True, stdout=subprocess.PIPE,
                                            stderr=subprocess.DEVNULL, timeout=TIMEOUT_S, check=True)
                    status = int(result.stdout)
                    outcome = "delivered" if 200 <= status < 300 else "http_error"
                    retry = status in (408, 429) or status >= 500
                except (OSError, ValueError, subprocess.SubprocessError):
                    outcome, retry = "transport_error", True
                final = not retry or attempt == ATTEMPTS
                receipt(event, outcome, attempt=attempt, status=status, final=final,
                        started_ns=started, done_ns=time.monotonic_ns())
                if final:
                    break
                time.sleep(attempt / 4)

    def close(self):
        self.closed.set()
        self.worker.join(timeout=8)
        if self.worker.is_alive():
            while True:
                try:
                    receipt(self.items.get_nowait(), "shutdown")
                except queue.Empty:
                    break
            print('{"kind":"alert_delivery","outcome":"shutdown_deadline"}', file=sys.stderr, flush=True)


if __name__ == "__main__":
    try:
        message = json.load(sys.stdin)
        print(post(message["settings"], message["event"]))
    except (OSError, ValueError, TypeError, KeyError, http.client.HTTPException):
        # The URL, response body and credentials may be sensitive.
        sys.exit(1)
