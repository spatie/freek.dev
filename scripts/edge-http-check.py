"""Read-only live probes for the PHP-style URL-only public edge cache.

Usage: python3 scripts/edge-http-check.py origin|enabled|prime|after-purge UNIQUE_KEY
Session-cookie probes are not production logins. Real authenticated origin behavior
is covered by the HTTP test suite; no production accounts or content are changed.
"""
import datetime
import hashlib
from html.parser import HTMLParser
import http.client
import io
import json
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import urlparse

MODE, KEY = sys.argv[1:3]
PATH = '/?edge_rollout_probe=' + KEY
PUBLIC_CACHE = 'max-age=60, public, s-maxage=86400'
COOKIES = ['freekdev_rust_session=invalid-probe', 'laravel_session=legacy-probe',
           'freek_dev_session=legacy-probe']


class PublicMarkup(HTMLParser):
    def __init__(self):
        super().__init__()
        self.private_fields = False
        self.same_origin_form = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag in ['input', 'meta'] and attrs.get('name', '').lower() in ['_token', 'csrf-token', 'csrf_token']:
            self.private_fields = True
        if tag == 'form':
            action = urlparse(attrs.get('action', ''))
            if not action.netloc or action.netloc == 'freek.dev':
                self.same_origin_form = True


def get(path, headers=()):
    args = ['curl', '--silent', '--show-error', '--max-time', '30', '--include', 'https://freek.dev' + path]
    for name, value in headers:
        args += ['--header', name + ': ' + value]
    response = subprocess.run(args, capture_output=True, timeout=35)
    assert response.returncode == 0, 'Live HTTP request failed; raw output withheld'
    raw, body = response.stdout.split(b'\r\n\r\n', 1)
    fields = http.client.parse_headers(io.BytesIO(raw.split(b'\r\n', 1)[1] + b'\r\n\r\n'))
    markup = PublicMarkup()
    markup.feed(body.decode('utf-8', errors='replace'))
    result = {'path': path, 'request_header_names': [name for name, _ in headers],
              'http': int(raw.splitlines()[0].split()[1]),
              'cache_control': fields.get('cache-control'), 'edge_status': fields.get('cf-cache-status'),
              'age': fields.get('age'),
              'set_cookie_names': [value.split('=', 1)[0].strip() for value in fields.get_all('set-cookie', [])],
              'private_fields': markup.private_fields, 'same_origin_form': markup.same_origin_form,
              'body_hash': hashlib.sha256(body).hexdigest()}
    proof['checks'].append(result)
    return result


def public(result):
    assert result['http'] == 200, result
    assert result['cache_control'] == PUBLIC_CACHE, result
    assert set(result['set_cookie_names']) <= {'__cf_bm'}, result
    assert not result['private_fields'] and not result['same_origin_form'], result


def private(result):
    assert result['edge_status'] != 'HIT', result
    assert 'no-store' in (result['cache_control'] or ''), result


def warm(path):
    for _ in range(4):
        result = get(path)
        public(result)
        if result['edge_status'] == 'HIT':
            return result
        time.sleep(1)
    raise AssertionError('Public URL did not become an edge HIT')


proof = {'mode': MODE, 'verified_at': datetime.datetime.now(datetime.timezone.utc).isoformat(),
         'production_content_writes': False, 'production_login': False,
         'semantics': 'PHP-style URL-only public cache; private routes always no-store', 'checks': []}
try:
    if MODE in ['origin', 'enabled']:
        paths = [PATH, '/3230-detecting-suspicious-logins-in-your-laravel-app', '/feed', '/feed/php', '/feed/originals']
        for path in paths:
            public(get(path))
        for path in ['/login', '/register', '/password/reset', '/community', '/search?query=laravel',
                     '/admin', '/admin/posts', '/mcp/posts', '/newsletter/recommend',
                     '/testimonials/create', '/?preview_secret=edge-probe']:
            for headers in [[], [('cookie', COOKIES[0])]]:
                private(get(path, headers))
        if MODE == 'origin':
            for cookie in COOKIES:
                private(get(PATH, [('cookie', cookie)]))
            for name, value in [('authorization', 'Bearer invalid-probe'), ('range', 'bytes=0-10')]:
                private(get(PATH, [(name, value)]))
        else:
            # Cloud intentionally ignores session cookies for a warmed PUBLIC URL.
            for path in paths:
                warm(path)
                for cookie in COOKIES:
                    result = get(path, [('cookie', cookie)])
                    if result['edge_status'] == 'HIT':
                        public(result)
                    else:
                        private(result)
            # A session-bearing first request must not poison the guest cache.
            for index, cookie in enumerate(COOKIES):
                path = PATH + '&session_first=' + str(index)
                private(get(path, [('cookie', cookie)]))
                warm(path)
                result = get(path, [('cookie', cookie)])
                if result['edge_status'] == 'HIT':
                    public(result)
                else:
                    private(result)
            for name, value in [('authorization', 'Bearer invalid-probe'), ('range', 'bytes=0-10')]:
                result = get(PATH, [(name, value)])
                if result['edge_status'] == 'HIT':
                    assert result['http'] in [200, 206] and result['cache_control'] == PUBLIC_CACHE, result
                    assert not result['private_fields'] and not result['same_origin_form'], result
                else:
                    private(result)
    elif MODE == 'prime':
        warm(PATH)
    elif MODE == 'after-purge':
        first = get(PATH)
        public(first)
        assert first['edge_status'] == 'MISS', first
        warm(PATH)
    else:
        raise ValueError('Unknown probe mode')
    proof['passed'] = True
finally:
    output = Path(sys.argv[3]) if len(sys.argv) > 3 else Path('.amp/in/artifacts') / ('edge-http-' + MODE + '-' + KEY + '.json')
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(proof, indent=2))
print(json.dumps(proof, indent=2))
