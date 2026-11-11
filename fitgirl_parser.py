"""
Turns a FitGirl repack page (or a pasted list of hoster links) into download items.

An item is a dict: {'host', 'original', 'direct', 'filename', 'text'}.
'direct' is None for hosts whose real file URL expires quickly; those are resolved right before
the download starts (and again if the link expires mid-download) through FitGirlParser.resolve().
"""
import re
import time
import urllib.parse

import requests
from bs4 import BeautifulSoup

HEADERS = {
    'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
    'Accept-Language': 'en-US,en;q=0.9',
}

KNOWN_HOSTS = {
    'FuckingFast': ['fuckingfast.co', 'fuckingfast'],
    'FileKeeper': ['filekeeper.net', 'filekeeper'],
    'Pixeldrain': ['pixeldrain.com'],
    'DataNodes': ['datanodes.to', 'datanodes'],
    'MultiUpload': ['multiupload.net', 'multiupload'],
    'FileRacer': ['fileracer.com', 'fileracer'],
    'MediaFire': ['mediafire.com'],
    'Gofile': ['gofile.io'],
    'Krakenfiles': ['krakenfiles.com'],
    'FastClick': ['fastclick.to'],
}

DIRECT_FILES = 'Direct links'
# Hosts the built-in downloader can turn into a real file URL, most reliable first.
# FuckingFast usually sits behind a Cloudflare browser check, so it is the last resort.
# DataNodes and the rest need a captcha in a browser and are not offered.
DOWNLOADABLE_HOSTS = ('FileKeeper', 'Pixeldrain', DIRECT_FILES, 'FuckingFast')

ARCHIVE_RE = re.compile(r'\.(bin|rar|zip|7z|exe|iso|doi|\d{3})$', re.I)
URL_RE = re.compile(r'https?://[^\s"\'<>]+')
SKIP_PARTS = ('fitgirl-repacks.site/category', 'fitgirl-repacks.site/page', 'fitgirl-repacks.site/tag',
              'wordpress.org', 'disqus.com', 'twitter.com', 'facebook.com', 'donate')


def referer_for(url):
    if 'dlproxy' in url or 'filekeeper' in url:
        return 'https://filekeeper.net/download'
    if 'fuckingfast' in url:
        return 'https://fuckingfast.co/'
    return 'https://fitgirl-repacks.site/'


def host_of(url):
    low = url.lower()
    for host_name, domains in KNOWN_HOSTS.items():
        if any(dom in low for dom in domains):
            return host_name
    return None


def is_repack_page(url):
    netloc = urllib.parse.urlparse(url).netloc.lower()
    return netloc.endswith('fitgirl-repacks.site') and not netloc.startswith('paste.')


class ResolveError(Exception):
    """A hoster would not give us a real file URL. The message is shown to the user."""


class FitGirlParser:
    def __init__(self, session=None):
        self.session = session or requests.Session()
        self.session.headers.update(HEADERS)

    # ------------------------------------------------------------------ input
    def parse_input(self, text):
        """Accepts whatever the user pasted: a repack page URL, or any text containing hoster links."""
        text = (text or '').strip()
        if not text:
            return {'success': False, 'error': 'Paste a FitGirl repack link first.'}
        urls = [u.rstrip('.,;)') for u in URL_RE.findall(text)]
        if not urls and ' ' not in text and '.' in text:
            urls = ['https://' + text]          # bare "fitgirl-repacks.site/some-game/"

        pages = [u for u in urls if is_repack_page(u)]
        if pages:
            return self.parse_url(pages[0])

        categorized = self._categorize_links([{'url': u, 'text': ''} for u in urls])
        if not categorized:
            return {'success': False, 'error': 'No FitGirl page or file host links found in the pasted text.'}
        first = next(iter(categorized.values()))[0]['filename']
        title = re.sub(r'(\.part\d+)?\.\w+$', '', first, flags=re.I)
        title = re.sub(r'[_ ]*-*[_ ]*fitgirl-repacks\.site[_ ]*-*[_ ]*', '', title, flags=re.I).strip(' _-.')
        return self._result(title or 'FitGirl download', title, '', categorized)

    def parse_url(self, url):
        url = url.strip()
        if not url.startswith(('http://', 'https://')):
            url = 'https://' + url

        try:
            resp = self.session.get(url, timeout=15)
            resp.raise_for_status()
        except Exception as e:
            return {'success': False, 'error': f"Failed to fetch page: {e}"}

        soup = BeautifulSoup(resp.text, 'html.parser')

        title_el = soup.find('h1', class_='entry-title') or soup.find('h1') or soup.find('title')
        title = title_el.get_text(strip=True) if title_el else "FitGirl Download"
        clean_title = re.sub(r'[\\/*?:"<>|]', '', title).replace('–', '-').strip()

        content = soup.find('div', class_='entry-content') or soup

        all_links = []
        for a in content.find_all('a', href=True):
            href = a['href'].strip()
            text = a.get_text(strip=True)
            if href and not href.startswith('#') and not href.startswith('javascript:'):
                all_links.append({'url': href, 'text': text})

        return self._result(clean_title, title, url, self._categorize_links(all_links))

    @staticmethod
    def _result(title, raw_title, source_url, categorized):
        return {
            'success': True,
            'title': title,
            'raw_title': raw_title,
            'source_url': source_url,
            'categorized_links': categorized,
            'total_found': sum(len(links) for links in categorized.values()),
        }

    def _categorize_links(self, links):
        hosts = {name: [] for name in KNOWN_HOSTS}
        hosts['Pastebin / Pastes'] = []
        hosts[DIRECT_FILES] = []
        seen_urls = set()

        for link_obj in links:
            url = link_obj['url']
            if url in seen_urls:
                continue
            seen_urls.add(url)
            if any(part in url for part in SKIP_PARTS):
                continue

            host = host_of(url)
            text = link_obj.get('text') or ''
            filename = self.infer_filename_from_url(url)
            item = {'host': host, 'original': url, 'direct': None, 'filename': filename, 'text': text or filename}

            if host == 'Pixeldrain':
                item['direct'] = self.resolve_pixeldrain(url)
                hosts[host].append(item)
            elif host in ('FileKeeper', 'FuckingFast'):
                if not ARCHIVE_RE.search(filename) and '.' in text:
                    item['filename'] = text
                hosts[host].append(item)            # resolved lazily, the links expire
            elif host:
                item['direct'] = url
                hosts[host].append(item)
            elif any(p in url for p in ('paste.fitgirl-repacks.site', 'filecrypt.cc', 'pastebin.com')):
                item.update(direct=url, filename='paste_link', text=text or 'Paste Link')
                hosts['Pastebin / Pastes'].append(item)
            elif ARCHIVE_RE.search(urllib.parse.urlparse(url).path):
                item.update(host=DIRECT_FILES, direct=url)
                hosts[DIRECT_FILES].append(item)

        return {k: v for k, v in hosts.items() if v}

    # -------------------------------------------------------------- resolving
    def resolve(self, item):
        """Fresh direct file URL for an item. Raises ResolveError with a readable reason. Thread-safe."""
        host = item.get('host')
        if host == 'FileKeeper':
            return self.resolve_filekeeper(item['original'])
        if host == 'FuckingFast':
            return self.resolve_fuckingfast(item['original'])
        if host == 'Pixeldrain':
            return self.resolve_pixeldrain(item['original'])
        if host in DOWNLOADABLE_HOSTS or host is None:
            return item.get('direct') or item.get('original')
        raise ResolveError(f"{host} needs a browser (captcha), pick another mirror")

    @staticmethod
    def resolve_pixeldrain(url):
        match = re.search(r'pixeldrain\.com/u/([a-zA-Z0-9]+)', url)
        if match:
            return f"https://pixeldrain.com/api/file/{match.group(1)}?download"
        return url

    @staticmethod
    def resolve_filekeeper(url, max_retries=4):
        """
        Replays the landing page's own form: read the download code from #download-countdown and post
        it back to the page. The answer is a 302 to the file server (currently edge*.fetchio.cc).
        Anything else (ads page, captcha, password prompt) is rejected, never returned as a file URL.
        """
        s = requests.Session()
        s.headers.update(HEADERS)
        reason = "no answer from FileKeeper"

        for attempt in range(max_retries):
            if attempt:
                time.sleep(1.5 * attempt)
            try:
                r = s.get(url, headers={'Referer': 'https://fitgirl-repacks.site/'}, timeout=15)
                if r.status_code == 404:
                    raise ResolveError("file was removed from FileKeeper")
                if r.status_code in (429, 503):
                    reason = f"FileKeeper is rate limiting (HTTP {r.status_code})"
                    continue
                el = BeautifulSoup(r.text, 'html.parser').find(id='download-countdown')
                if not el:
                    reason = "FileKeeper page had no download button (file removed or page changed)"
                    continue
                if el.get('data-has-captcha') == 'true':
                    raise ResolveError("FileKeeper asks for a captcha on this file")
                if el.get('data-has-password') == 'true':
                    raise ResolveError("FileKeeper file is password protected")

                payload = {
                    'op': 'download2',
                    'id': el.get('data-code', ''),
                    'rand': el.get('data-rand', ''),
                    'referer': el.get('data-referer', ''),
                    'method_free': el.get('data-method', ''),
                    'down_direct': '1',
                }
                resp = s.post(url, data=payload, allow_redirects=False, timeout=15,
                              headers={'Referer': url, 'Origin': 'https://filekeeper.net'})
                loc = resp.headers.get('Location', '')
                if resp.status_code in (301, 302, 303, 307) and loc.startswith('http'):
                    if 'filekeeper.net' not in urllib.parse.urlparse(loc).netloc:
                        return loc
                    reason = "FileKeeper sent the request back to its own page"
                else:
                    reason = f"FileKeeper did not hand out a file link (HTTP {resp.status_code})"
            except requests.RequestException as exc:
                reason = f"FileKeeper connection problem: {exc.__class__.__name__}"
        raise ResolveError(reason)

    @staticmethod
    def resolve_fuckingfast(url, max_retries=3):
        """The landing page carries the real link inside its download script: window.open("https://.../dl/...")."""
        page_url = url.split('#', 1)[0]
        reason = "no answer from FuckingFast"
        for attempt in range(max_retries):
            if attempt:
                time.sleep(2.0 * attempt)
            try:
                r = requests.get(page_url, headers={**HEADERS, 'Referer': 'https://fitgirl-repacks.site/'}, timeout=15)
            except requests.RequestException as exc:
                reason = f"FuckingFast connection problem: {exc.__class__.__name__}"
                continue
            if r.headers.get('Cf-Mitigated') == 'challenge' or 'Just a moment' in r.text[:400]:
                raise ResolveError("FuckingFast is behind a Cloudflare browser check, use the FileKeeper mirror")
            if r.status_code == 404:
                raise ResolveError("file was removed from FuckingFast")
            m = re.search(r'''window\.open\(\s*["'](https?://[^"']+/dl/[^"']+)["']''', r.text)
            if m:
                return m.group(1)
            reason = f"FuckingFast page had no download link (HTTP {r.status_code})"
        raise ResolveError(reason)

    @staticmethod
    def infer_filename_from_url(url):
        parsed = urllib.parse.urlparse(url)
        fragment = urllib.parse.unquote(parsed.fragment or '')
        if ARCHIVE_RE.search(fragment):             # fuckingfast.co/<id>#<real file name>
            name = fragment.split('/')[-1]
        else:
            name = urllib.parse.unquote(parsed.path.split('/')[-1])
        name = re.sub(r'[<>:"/\\|?*]', '_', name).strip()
        return name if len(name) >= 3 else "fitgirl_part.bin"
