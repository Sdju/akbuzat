import http.server
import os
import socketserver
import sys


class Demo(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = f"Akbuzat demo\npid={os.getpid()}\npath={self.path}\n".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def address_string(self):
        return "unix"


with socketserver.UnixStreamServer(sys.argv[1], Demo) as server:
    server.serve_forever()
