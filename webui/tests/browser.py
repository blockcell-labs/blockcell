import json
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


ORIGIN = 'http://127.0.0.1:3217'
PAGES = ['Chat', 'Subtasks', 'Scheduled', 'Dashboard', 'Evolution', 'Channels', 'Skills',
         'Memory', 'Outputs', 'LLM Config', 'Persona', 'Ghost Maintenance', 'Alerts',
         'Streams', 'Files', 'Settings']


class Gateway:
    def __init__(self):
        self.errors = []
        self.writes = []
        self.chats = []
        self.highlight_requests = []
        self.selection = {}
        self.raw_revision = 'raw-1'
        self.config = {
            '_revision': 'models-1', 'network': {},
            'agents': {'defaults': {'provider': 'local', 'model': 'mock-model'},
                       'list': [{'id': 'default', 'enabled': True}, {'id': 'ops', 'enabled': True}]},
            'providers': {'local': {'apiType': 'ollama', 'apiBase': 'http://localhost:11434'}},
        }

    def read(self, path):
        data = {
            'health': {'status': 'ok', 'version': 'mock', 'model': 'mock-model', 'uptime_secs': 11},
            'config': self.config, 'config/provider-presets': [],
            'config/raw': {'status': 'ok', 'revision': self.raw_revision, 'content': '{}', 'path': 'mock.json'},
            'config/plugins': {'selection': self.selection,
                               'restartRequired': 'only' in self.selection or bool(self.selection.get('exclude')), 'plugins': [
                {'id': 'tools.local', 'scope': 'agent', 'state': 'not_included' if 'only' in self.selection else 'selected',
                 'requires': ['mock.core'], 'agents': {'ops': {'state': 'excluded', 'path': 'ops.exclude'}}},
                {'id': 'job.demo', 'scope': 'process', 'state': 'not_compiled', 'requires': [], 'agents': {}},
            ]},
            'sessions': {'sessions': [], 'total': 0, 'next_cursor': None},
            'tasks': {'tasks': [], 'running': 0, 'completed': 0, 'queued': 0, 'failed': 0},
            'cron': {'jobs': [], 'count': 0}, 'stats': {}, 'pool/status': {'using_pool': False, 'entries': []},
            'tools': {'tools': [], 'count': 0}, 'skills': {'skills': [], 'count': 0},
            'toggles': {'tools': {}, 'skills': {}}, 'memory': [{'id': 'foo', 'content': 'Fixture memory'}],
            'memory/stats': {'total_active': 1, 'long_term': 0, 'short_term': 1},
            'channels': {'channels': [], 'agentIds': ['default', 'ops']}, 'channels/status': {'channels': []},
            'evolution': {'records': [], 'count': 0}, 'evolution/tool-evolutions': {'records': [], 'count': 0},
            'evolution/summary': {'skill_evolution': {}, 'tool_evolution': {}, 'inventory': {}},
            'files': {'entries': [], 'count': 0, 'path': ''},
            'persona/files': {'files': []}, 'alerts': {'rules': [], 'count': 0}, 'alerts/history': {'history': []},
            'streams': {'streams': [{'stream_id': 'probe-stream', 'status': 'connected',
                                     'message_count': 2, 'buffered': 2}], 'count': 1},
            'streams/probe-stream/data': {'messages': [{'timestamp': 1000, 'data': '1'},
                                                       {'timestamp': 2000, 'data': '2'}]},
            'ghost/activity': {'activities': [], 'count': 0},
            'ghost/config': {'enabled': False, 'schedule': 'daily', 'model': None, 'maxSyncsPerDay': 2, 'autoSocial': False},
            'ghost/model-options': {'providers': ['local'], 'default_model': 'mock-model'},
        }
        if path.startswith('sessions/'):
            return {'session_id': path.split('/')[1], 'messages': []}
        if path not in data:
            self.errors.append('unmocked GET ' + path)
        return data.get(path, {})

    def route(self, route):
        request = route.request
        url = urlsplit(request.url)
        if 'code-highlight' in url.path or 'react-syntax-highlighter' in url.path:
            self.highlight_requests.append(url.path)
        if url.path.startswith('/v1/'):
            path = url.path[4:]
            if request.method == 'GET':
                return route.fulfill(json=self.read(path))
            body = request.post_data_json
            self.writes.append((request.method, path, body))
            if path in ('config/raw', 'config/plugins', 'config'):
                previous = {'config/raw': self.raw_revision, 'config/plugins': self.selection,
                            'config': self.config['_revision']}[path]
                if body.get('previous', body.get('revision')) != previous:
                    return route.fulfill(json={'status': 'error', 'message': 'Revision conflict'})
                if path == 'config/plugins':
                    self.selection = body['selection']
                elif path == 'config/raw':
                    self.raw_revision = 'next'
                else:
                    self.config['_revision'] = 'next'
            if path == 'memory/foo':
                return route.fulfill(json={'error': 'Mock deletion denied'})
            if path == 'memory':
                return route.fulfill(json={'error': 'Mock storage unavailable'})
            if path not in ('config', 'config/raw', 'config/plugins', 'config/test-provider', 'config/reload'):
                self.errors.append('unexpected write: ' + path)
            return route.fulfill(json={'status': 'ok', 'message': 'mock saved', 'revision': 'next'})
        if request.url.startswith(ORIGIN + '/'):
            return route.continue_()
        if url.hostname == 'fonts.googleapis.com':
            return route.fulfill(content_type='text/css', body='')
        self.errors.append('unexpected external request: ' + request.url)
        route.abort()

    def socket(self, ws):
        def receive(payload):
            event = json.loads(payload)
            if event['type'] == 'chat':
                self.chats.append(event)
                scope = {'agent_id': event['agent_id'], 'channel': 'ws', 'chat_id': 'fixture-chat', 'session_id': 'fixture-session'}
                if event['content'] == 'stream code':
                    self.stream = ws
                    self.scope = scope
                    ws.send(json.dumps({**scope, 'type': 'token', 'delta': '```js\nconst answer = '}))
                    return
                ws.send(json.dumps({**scope, 'type': 'session_bound', 'client_chat_id': event.get('chat_id', '')}))
                ws.send(json.dumps({**scope, 'type': 'message_done', 'agent_id': 'other', 'content': 'Wrong agent'}))
                ws.send(json.dumps({**scope, 'type': 'message_done', 'content': 'Fixture response'}))
        ws.on_message(receive)


def markdown_chat(page, gateway, main, editor):
    editor.fill('stream code')
    editor.press('Enter')
    expect(main).to_contain_text('```js')
    gateway.stream.send(json.dumps({**gateway.scope, 'type': 'token', 'delta': '42;'}))
    expect(main).to_contain_text('const answer = 42;')
    expect(main.locator('pre')).to_have_count(0)
    assert not gateway.highlight_requests, gateway.highlight_requests

    source = 'const answer = 42;'
    raw = '<b>literal & safe</b>'
    message = (f'```js\n{source}\n```\n\n```python\nprint(True)\n```\n\n'
               f'```not-a-language\n{raw}\n```\n\n```\nplain fence\n```\n\nInline `snippet`')
    gateway.stream.send(json.dumps({**gateway.scope, 'type': 'message_done', 'content': message}))
    blocks = main.locator('.chat-markdown pre')
    expect(blocks).to_have_count(4)
    for index in (0, 1):
        expect(blocks.nth(index).locator('code .token').first).to_be_attached()
    assert gateway.highlight_requests
    expect(blocks.nth(0)).to_have_text(source)
    expect(blocks.nth(2)).to_have_text(raw)
    expect(blocks.nth(2).locator('b, .token')).to_have_count(0)
    expect(blocks.nth(3)).to_have_text('plain fence')
    expect(main.locator('.chat-markdown p code')).to_have_text('snippet')
    page.context.grant_permissions(['clipboard-read', 'clipboard-write'], origin=ORIGIN)
    for index, value in [(0, source), (2, raw)]:
        block = blocks.nth(index).locator('..')
        block.get_by_role('button', name='Copy', exact=True).click()
        expect(block.get_by_role('button', name='Copied')).to_be_visible()
        assert page.evaluate('navigator.clipboard.readText()') == value


def run(page, gateway):
    page.goto(ORIGIN, wait_until='domcontentloaded')
    nav = page.locator('aside nav')
    main = page.locator('main')
    nav.get_by_text('Advanced', exact=True).click()
    for name in PAGES:
        nav.get_by_text(name, exact=True).click()
        title = {'Chat': 'Blockcell', 'Scheduled': 'Scheduled Jobs', 'Evolution': 'Self-Evolution',
                 'Outputs': 'My Outputs', 'LLM Config': 'LLM Configuration'}.get(name, name)
        expect(main.get_by_text(title, exact=True).first).to_be_visible()
        print('Opened:', name, flush=True)
        if name == 'Streams':
            stream = main.get_by_text('probe-stream', exact=True)
            expect(stream).to_be_visible()
            assert not page.evaluate("performance.getEntriesByType('resource').some(r => /recharts|stream-chart/.test(r.name))")
            stream.click()
            expect(main.locator('.recharts-line-curve')).to_be_visible(timeout=10000)
            stream.click()
            expect(main.locator('.recharts-surface')).to_have_count(0)
        if name == 'Chat':
            editor = main.locator('textarea')
            editor.fill('fixture question')
            editor.press('Enter')
            expect(main).to_contain_text('Fixture response')
            expect(main).not_to_contain_text('Wrong agent')
            assert gateway.chats[0]['agent_id'] == 'default'
            markdown_chat(page, gateway, main, editor)
        if name == 'Scheduled':
            main.get_by_text('Create Job', exact=True).click()
            create = main.get_by_role('button', name='Create', exact=True)
            expect(create).to_be_disabled()
            main.get_by_placeholder('Job name').fill('Browser fixture')
            main.get_by_placeholder('Message / task content').fill('Sample')
            expect(create).to_be_enabled()
        if name == 'Alerts':
            main.get_by_text('Create Rule', exact=True).click()
            create = main.get_by_role('button', name='Create', exact=True)
            expect(create).to_be_disabled()
            main.get_by_placeholder('Rule name').fill('Fixture rule')
            main.get_by_placeholder('Threshold').fill('5')
            expect(create).to_be_enabled()
        if name == 'Memory':
            main.locator('.group button').click()
            main.get_by_text('Delete', exact=True).click()
            expect(main.get_by_text('Delete', exact=True)).not_to_be_visible()
            expect(main.get_by_role('alert')).to_have_text('Mock deletion denied')
            expect(main).to_contain_text('Fixture memory')
            main.get_by_text('Add Memory', exact=True).click()
            content = main.get_by_placeholder('Content', exact=True)
            content.fill('Keep this draft')
            main.get_by_text('Save', exact=True).click()
            expect(main).to_contain_text('Mock storage unavailable')
            expect(content).to_have_value('Keep this draft')
            nav.locator('select').select_option('ops')
            expect(main).to_contain_text('Agent: ops')
            expect(content).not_to_be_visible()
            main.get_by_text('Add Memory', exact=True).click()
            expect(content).to_have_value('')
            nav.locator('select').select_option('default')
        if name == 'LLM Config':
            endpoint = main.get_by_placeholder('https://...', exact=True)
            endpoint.fill('http://localhost:11435')
            main.get_by_text('Test Connection', exact=True).click()
            expect(main).to_contain_text('mock saved')
            assert gateway.writes[-1][2]['api_base'] == 'http://localhost:11435'
            gateway.config['_revision'] = 'models-2'
            main.get_by_text('Save', exact=True).click()
            expect(main).to_contain_text('Revision conflict')
            expect(endpoint).to_have_value('http://localhost:11435')
            main.get_by_title('Refresh').click()
            expect(endpoint).to_have_value('http://localhost:11434')
            endpoint.fill('http://localhost:11435')
            expect(main).not_to_contain_text('Revision conflict')
            main.get_by_text('Save', exact=True).click()
            expect(main).to_contain_text('Configuration saved')
            stale, patch = [body for method, path, body in gateway.writes if (method, path) == ('PATCH', 'config')]
            assert stale['revision'] == 'models-1'
            assert patch['domain'] == 'models' and patch['revision'] == 'models-2'
            assert patch['providers']['local']['apiBase'] == 'http://localhost:11435'
    main.get_by_text('Light', exact=True).click()
    assert page.evaluate('localStorage.blockcell_theme') == 'light'
    main.get_by_text('中文', exact=True).click()
    expect(main).to_contain_text('插件管理')
    main.get_by_text('English', exact=True).click()
    main.get_by_text('Plugins', exact=True).click()
    expect(main).to_contain_text('ops.exclude')
    expect(main).to_contain_text('mock.core')
    expect(main).to_contain_text('Not compiled into this build')
    mode = main.get_by_role('checkbox', name='Restrict root selection')
    mode.check()
    gateway.selection = {'exclude': ['job.demo']}
    save = main.get_by_role('button', name='Save', exact=True)
    save.click()
    expect(main.get_by_role('alert')).to_contain_text('Revision conflict')
    expect(mode).to_be_checked()
    assert gateway.writes[-1] == ('PUT', 'config/plugins', {'previous': {}, 'selection': {'only': []}})
    page.once('dialog', lambda dialog: dialog.accept())
    main.get_by_title('Refresh').click()
    excluded = main.get_by_role('checkbox', name='job.demo Exclude')
    expect(excluded).to_be_checked()
    mode.check()
    save.click()
    expect(main).to_contain_text('Restart the service')
    expect(main).to_contain_text('Not on the allowlist')
    mode.uncheck()
    excluded.uncheck()
    save.click()
    expect(main.get_by_text('Selected', exact=True)).to_be_visible()
    expect(main).not_to_contain_text('Restart the service')
    assert gateway.writes[-1] == ('PUT', 'config/plugins', {
        'previous': {'only': [], 'exclude': ['job.demo']}, 'selection': {'exclude': []}})
    main.get_by_title('Back').click()
    main.get_by_text('Edit Configuration', exact=True).click()
    raw = main.locator('textarea')
    draft = '{"sample":true}'
    raw.fill(draft)
    gateway.raw_revision = 'raw-2'
    save.click()
    expect(main).to_contain_text('Revision conflict')
    expect(raw).to_have_value(draft)
    assert gateway.writes[-1] == ('PUT', 'config/raw', {'content': draft, 'revision': 'raw-1'})
    main.locator('button:has(.lucide-refresh-cw)').click()
    expect(raw).to_have_value('{}')
    raw.fill(draft)
    save.click()
    main.get_by_text('Got it', exact=True).click()
    assert gateway.writes[-1][2]['revision'] == 'raw-2'
    save.click()
    main.get_by_text('Got it', exact=True).click()
    assert gateway.writes[-1][2]['revision'] == 'next'
    assert not gateway.errors, gateway.errors
    print('PASS: 16 pages, chat, forms, memory isolation and configuration conflicts')


if __name__ == '__main__':
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(args=['--single-process', '--no-zygote', '--disable-gpu'])
        context = browser.new_context(service_workers='block', viewport={'width': 1440, 'height': 960})
        gateway = Gateway()
        context.route('**/*', gateway.route)
        context.route_web_socket('**/v1/ws', gateway.socket)
        context.add_init_script('''
            window.BLOCKCELL_API_BASE = 'http://gateway.invalid';
            window.BLOCKCELL_WS_URL = 'ws://gateway.invalid/v1/ws';
            sessionStorage.blockcell_token = 'fixture';
            localStorage.blockcell_wizard_done = '1';
            localStorage.blockcell_locale = 'en';
        ''')
        page = context.new_page()
        page.set_default_timeout(6000)
        page.on('pageerror', lambda error: gateway.errors.append(str(error)))
        try:
            run(page, gateway)
        except Exception:
            print(gateway.errors, gateway.writes, gateway.chats, page.locator('body').inner_text()[:800])
            raise
        finally:
            browser.close()
