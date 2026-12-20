import json
import threading
from urllib.request import Request, urlopen
from urllib.error import HTTPError

import pytest
from test_stream import load
from test_simulation import archive


def test_private_simulation_api_reexecutes_m2_and_never_exports_guest_code(tmp_path):
    server = load().make_server(tmp_path / 'empty')
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url, token = server.url.split('/#')
    source = archive()
    source['records'][0]['output_files']['/code/private'] = '736563726574'
    def request(headers):
        return Request(url + '/api/simulate', data=json.dumps({'archive': source}).encode(),
                       headers=headers, method='POST')
    try:
        with pytest.raises(HTTPError) as denied:
            urlopen(request({'Content-Type': 'application/json'}))
        assert denied.value.code == 403
        with urlopen(request({'Content-Type': 'application/json', 'Authorization': 'Bearer ' + token})) as response:
            result = json.load(response)
        assert result['simulation']['first_divergence'] is None
        assert '/code' not in json.dumps(result)
        assert result['records'][-1]['output_hash'] == source['records'][-1]['output_hash']
        with pytest.raises(HTTPError) as denied:
            urlopen(request({'Authorization': 'Bearer ' + token, 'Origin': 'https://evil.example'}))
        assert denied.value.code == 403
        duplicate = b'{"archive":null,"archive":' + json.dumps(source).encode() + b'}'
        with pytest.raises(HTTPError) as invalid:
            urlopen(Request(url + '/api/simulate', data=duplicate,
                            headers={'Authorization': 'Bearer ' + token}, method='POST'))
        assert invalid.value.code == 400
        with pytest.raises(HTTPError) as invalid:
            urlopen(Request(url + '/api/simulate', data=b'{}',
                            headers={'Authorization': 'Bearer ' + token, 'Content-Length': str(16 * 1024 * 1024 + 1)}, method='POST'))
        assert invalid.value.code == 400
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


@pytest.mark.parametrize('status', [[], {}])
def test_snapshot_invalid_status_clears_records_and_recovers(tmp_path, status):
    path = tmp_path / 'export.jsonl'
    record = archive()['records'][0]
    valid = json.dumps(record) + '\n'
    path.write_text(valid)
    server = load().make_server(path)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url, token = server.url.split('/#')

    def snapshot():
        request = Request(url + '/api/snapshot', headers={'Authorization': 'Bearer ' + token})
        with urlopen(request, timeout=5) as response:
            assert response.status == 200
            return json.load(response)

    try:
        assert snapshot()['state'] == 'observing'
        record['status'] = status
        path.write_text(json.dumps(record) + '\n')
        invalid = snapshot()
        assert invalid['state'] == 'error'
        assert invalid['records'] == []
        assert 'invalid' in invalid['error']
        assert 'modified_at' not in invalid

        path.write_text('')
        empty = snapshot()
        assert empty['state'] == 'waiting'
        assert empty['records'] == []
        assert 'error' not in empty

        path.write_text(valid)
        recovered = snapshot()
        assert recovered['state'] == 'observing'
        assert recovered['records'][0]['record_hash'] == record['record_hash']
        assert 'error' not in recovered
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
