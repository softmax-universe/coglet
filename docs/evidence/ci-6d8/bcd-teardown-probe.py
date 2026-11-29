import sys, json, socket, tempfile
from pathlib import Path
sys.dont_write_bytecode = True
repo = Path('/home/ubuntu/.hermes/kanban/workspaces/t_01a2104f04bd501f/repo')
sys.path.insert(0, str(repo / 'sdk/surface-python'))
from coglet_surface.surface import Surface
from coglet_surface.codec import encode
from coglet_surface.transport import serve, frame
cfg = json.loads((repo / 'spec/fixtures/surface/adapter-config.json').read_text())
base = Path(__file__).resolve().parent
for label, how, partial in [('both', socket.SHUT_RDWR, b''), ('write', socket.SHUT_WR, b''), ('both-partial', socket.SHUT_RDWR, b'\x00'), ('write-partial', socket.SHUT_WR, b'\x00')]:
    with tempfile.TemporaryDirectory(dir=base) as d:
        client, server = socket.socketpair()
        surface = Surface(cfg['surface'], {g['coglet'] for g in cfg['grant']['entries']}, Path(d) / 'ledger', create=True, clock=lambda: 1000, stop=lambda: None)
        negotiated = [False]
        triggered = [False]
        cid = cfg['hello']['body']['correlation_id']
        client.sendall(frame(encode('surface::surface-message', dict(type='hello_reply', body=dict(selection={'version': '0.1'}, correlation_id=cid)))))
        def configured():
            negotiated[0] = True
        def poll():
            if negotiated[0] and not triggered[0]:
                triggered[0] = True
                surface.health()
                if partial:
                    client.sendall(partial)
                client.shutdown(how)
        try:
            serve(surface, server.fileno(), server.fileno(), hello_id=cid, configured=configured, poll=poll)
            result = 'clean EOF'
        except Exception as exc:
            result = f'{type(exc).__name__}: {exc}'
        print(json.dumps(dict(case=label, result=result, triggered=triggered[0], state=surface.state, grants=surface.grants)), flush=True)
        surface.close()
        server.close()
        client.close()
