import hashlib
import io
import unittest
import zipfile
from unittest.mock import patch
from acquire_fixtures import selected_bytes

class AcquisitionTests(unittest.TestCase):
    def test_nested_archives_pin_each_layer_and_bound_selected_members(self):
        def archive(name, payload):
            stream = io.BytesIO()
            with zipfile.ZipFile(stream, 'w') as z:
                z.writestr(name, payload)
                z.writestr('../unselected', b'never written')
            return stream.getvalue()
        original = b'original workbook'
        inner = archive('chapter/original.cell', original)
        outer = archive('examples.zip', inner)
        chain = [{'sha256': hashlib.sha256(outer).hexdigest(), 'member': 'examples.zip'},
                 {'sha256': hashlib.sha256(inner).hexdigest(), 'member': 'chapter/original.cell'}]
        entry = {'archive_chain': chain, 'sha256': hashlib.sha256(original).hexdigest()}
        self.assertEqual(selected_bytes(entry, outer), original)
        for index in range(2):
            changed = [dict(layer) for layer in chain]
            changed[index]['sha256'] = '0' * 64
            with self.assertRaisesRegex(ValueError, 'archive hash changed'):
                selected_bytes({**entry, 'archive_chain': changed}, outer)
        with self.assertRaisesRegex(ValueError, 'original size/hash mismatch'):
            selected_bytes({**entry, 'sha256': '0' * 64}, outer)
        with patch('acquire_fixtures.MAX_MEMBER', len(inner) - 1):
            with self.assertRaisesRegex(ValueError, 'member exceeds byte limit'):
                selected_bytes(entry, outer)
        with self.assertRaisesRegex(ValueError, 'nesting limit'):
            selected_bytes({**entry, 'archive_chain': chain * 3}, outer)
        with self.assertRaisesRegex(ValueError, 'ambiguous archive'):
            selected_bytes({**entry, 'archive_sha256': chain[0]['sha256']}, outer)

    def test_explicit_source_page_supplies_referrer_and_isolated_cookie(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        from threading import Thread
        from urllib.error import HTTPError
        from acquire_fixtures import download
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == '/page':
                    self.send_response(200)
                    self.send_header('Set-Cookie', 'download=public; Path=/')
                    self.end_headers()
                elif self.path == '/cookie-check':
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(self.headers.get('Cookie', '').encode())
                elif (self.path == '/original'
                      and self.headers.get('Cookie') == 'download=public'
                      and self.headers.get('Referer') == page):
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b'original workbook')
                else:
                    self.send_error(403)
            def log_message(self, *args):
                pass
        with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
            base = f'http://127.0.0.1:{server.server_port}'
            page = base + '/page'
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                self.assertEqual(download(base + '/original', page), b'original workbook')
                self.assertEqual(download(base + '/cookie-check'), b'')
                with self.assertRaises(HTTPError) as rejected:
                    download(base + '/original')
                with rejected.exception as response:
                    self.assertEqual(response.code, 403)
            finally:
                server.shutdown()
                thread.join()

    def test_pinned_archive_selects_only_requested_original(self):
        stream=io.BytesIO()
        with zipfile.ZipFile(stream,'w') as z:
            z.writestr('../unrelated',b'not extracted')
            z.writestr('chapter/original.cell',b'expected workbook')
        data=stream.getvalue()
        entry={'archive_sha256':hashlib.sha256(data).hexdigest(),'archive_member':'chapter/original.cell',
            'sha256':hashlib.sha256(b'expected workbook').hexdigest()}
        self.assertEqual(selected_bytes(entry,data),b'expected workbook')
        with self.assertRaises(ValueError):selected_bytes(entry,data+b'changed')
        with self.assertRaises(ValueError):selected_bytes({**entry,'sha256':'0'*64},data)

    def test_direct_download_never_accepts_changed_original(self):
        entry={'sha256':hashlib.sha256(b'original').hexdigest()}
        self.assertEqual(selected_bytes(entry,b'original'),b'original')
        with self.assertRaises(ValueError):selected_bytes(entry,b'updated')

    def test_anonymous_cookie_survives_download_redirect(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        from threading import Thread
        from acquire_fixtures import download
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == '/start':
                    self.send_response(302)
                    self.send_header('Set-Cookie', 'download=anonymous; Path=/')
                    self.send_header('Location', '/original')
                    self.end_headers()
                elif self.headers.get('Cookie') == 'download=anonymous':
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b'original workbook')
                else:
                    self.send_error(403)
            def log_message(self, *args):
                pass
        with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                self.assertEqual(download(f'http://127.0.0.1:{server.server_port}/start'), b'original workbook')
            finally:
                server.shutdown()
                thread.join()
