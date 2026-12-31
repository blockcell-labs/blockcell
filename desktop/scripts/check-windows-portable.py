import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid


def command(binary, *args, expected=0):
    result = subprocess.run([binary, *args], cwd=binary.parent, capture_output=True,
                            stdin=subprocess.DEVNULL, timeout=20)
    if result.returncode != expected:
        raise RuntimeError(f'{args} returned {result.returncode}, expected {expected}')
    return result.stdout if not expected else result.stderr


def check_gateway(binary, version, needs_setup):
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    with subprocess.Popen([binary, '--desktop-gateway', str(port)], cwd=binary.parent,
                          stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            child.stdin.write(f'{uuid.uuid4()}\n'.encode())
            child.stdin.flush()
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                if child.poll() is not None:
                    raise RuntimeError(f'Gateway exited during first run: {child.returncode}')
                connection = http.client.HTTPConnection('127.0.0.1', port, timeout=2)
                try:
                    connection.request('GET', '/v1/health')
                    response = connection.getresponse()
                    health = json.loads(response.read())
                    assert response.status == 200 and health['status'] == 'ok'
                    assert health['version'] == version and health['needs_model_setup'] is needs_setup
                    connection.request('GET', '/v1/config')
                    assert connection.getresponse().status in (401, 403)
                    return
                except OSError:
                    time.sleep(0.25)
                finally:
                    connection.close()
            raise RuntimeError('Gateway did not become ready')
        finally:
            child.kill()


def main(source, version):
    if os.name != 'nt' or (Path.home() / '.blockcell').exists():
        raise RuntimeError('Run only in a clean Windows CI profile')
    with tempfile.TemporaryDirectory() as directory:
        binary = Path(directory) / 'BlockCell 便携版.exe'
        shutil.copyfile(source, binary)
        assert command(binary, '--version').decode().strip() == f'blockcell {version}'
        assert b'gateway' in command(binary, '--help')
        assert b'CLI updater' in command(binary, 'upgrade', 'status', expected=1)
        command(binary, '--desktop-gateway', '0', expected=1)
        command(binary, '--desktop-gateway', '12345', expected=1)
        check_gateway(binary, version, needs_setup=True)
        command(binary, 'setup', '--channel', 'none', '--provider', 'ollama',
                '--model', 'test-model', '--skip-provider-test')
        check_gateway(binary, version, needs_setup=False)
        assert b'blockcell status' in command(binary, 'status')
        assert list(binary.parent.iterdir()) == [binary]
        print('PASS: standalone Windows CLI, updater isolation, first run and configured restart')


if __name__ == '__main__':
    main(*sys.argv[1:])
