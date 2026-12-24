#!/usr/bin/env python3
"""Serve the synthetic, silent CI fixture only, with bounded HTTP range support."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import sys

fixture = Path(sys.argv[1]).resolve()
page = b'<!doctype html><meta charset="utf-8"><title>ARX embedded CI</title><p>Local playback fixture</p>'
subtitle = b'1\n00:00:02,000 --> 00:01:20,000\nCI subtitle\n'


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_resource(True)

    def do_HEAD(self):
        self.send_resource(False)

    def send_resource(self, body):
        path = self.path.split('?', 1)[0]
        if path == '/':
            self.send_response(200)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(page)))
            self.end_headers()
            if body:
                self.wfile.write(page)
            return
        if path not in ('/fixture.mp4', '/fixture.srt'):
            self.send_error(404)
            return
        if path == '/fixture.srt':
            self.send_response(200)
            self.send_header('Content-Type', 'application/x-subrip')
            self.send_header('Content-Length', str(len(subtitle)))
            self.end_headers()
            if body:
                self.wfile.write(subtitle)
            return
        if self.headers.get('X-Embedded-Test') != 'arx-ci':
            self.send_error(403, 'Playback must preserve its custom request header')
            return
        size = fixture.stat().st_size
        start, end = 0, size - 1
        value = self.headers.get('Range')
        if value:
            match = re.fullmatch(r'bytes=(\d+)-(\d*)', value)
            if not match:
                self.send_error(416)
                return
            start = int(match[1])
            if match[2]:
                end = min(end, int(match[2]))
            if not 0 <= start <= end < size:
                self.send_error(416)
                return
            self.send_response(206)
            self.send_header('Content-Range', f'bytes {start}-{end}/{size}')
        else:
            self.send_response(200)
        self.send_header('Content-Type', 'video/mp4')
        self.send_header('Accept-Ranges', 'bytes')
        self.send_header('Content-Length', str(end - start + 1))
        self.end_headers()
        if body:
            try:
                with fixture.open('rb') as f:
                    f.seek(start)
                    remaining = end - start + 1
                    while remaining:
                        chunk = f.read(min(remaining, 65536))
                        if not chunk:
                            break
                        self.wfile.write(chunk)
                        remaining -= len(chunk)
            except (BrokenPipeError, ConnectionResetError):
                pass  # ExoPlayer may replace an in-flight range on seek.


ThreadingHTTPServer(('127.0.0.1', 18765), Handler).serve_forever()
