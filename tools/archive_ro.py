"""Read-only /events server for bellman replays.

The hub's own replay_partition, run in a separate process over a mount that holds only events/
(no spool/). A replay served from here neither reads the hub's live WAL nor loads the hub
process. Reason: the hub tore its spool during a replay it was serving on 2026-12-04, and two
earlier spool incidents (2026-11-21, 2026-11-29) line up with replays by commit time. Errors
return 503 like the hub, so a read that races compaction is retried by the replay.
"""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, '/app')
from hub import replay_partition  # noqa: E402


class Handler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def do_GET(self):
        url = urlsplit(self.path)
        try:
            if url.path != '/events':
                raise ValueError('only /events is served here')
            q = parse_qs(url.query)
            status, data = 200, replay_partition('/data', q['partition'][0], int(q['minute_ns'][0]))
        except Exception as exc:
            status, data = 503, {'error': str(exc)}
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


ThreadingHTTPServer(('0.0.0.0', 8766), Handler).serve_forever()
