"""Synthetic boundary tests; real producer/browser proof is live_browser.py."""
import copy
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from urllib.request import Request, urlopen
from urllib.error import HTTPError
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from live import LiveExport
from server import BASE, make_server
from tail import Tail

H='aa'*32; D='bb'*32; C='coglet:'+'cc'*32; S='surface:'+'dd'*32


def fixture():
    return {'version':1,'published_at':int(time.time()),'session':'ee'*32,'hub':H,'targets':[{'coglet':C,'device':D,'connected':True,'status':{'state':'running','step':str(2**64-1)},'events':[{'source':S,'target':C,'seq':str(2**64-1),'kind':'sensor.tick','correlation_id':'11'*16}]}], 'presence':{'cogent':'hub:'+H,'attention':C,'present':[],'limit':4,'revision':2**64-1}}


class LiveTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(); self.path=Path(self.temp.name)/'console.json'
        self.put(fixture()); self.live=LiveExport(self.path)
    def tearDown(self): self.temp.cleanup()
    def put(self,v): self.path.write_text(json.dumps(v));self.path.chmod(0o600)
    def test_topology_presence_state_and_lossless_counters(self):
        value=self.live.snapshot(); t=value['topology']
        self.assertTrue(t['presence']['known']);self.assertEqual(value['presence_revision'],str(2**64-1))
        self.assertEqual(value['events'][0]['seq'],str(2**64-1))
        self.assertEqual(next(n for n in t['nodes'] if n['id']==C)['state']['step'],str(2**64-1))
        self.assertEqual(t['edges'][0]['source'],S)
        self.assertNotIn('hex',json.dumps(value))
    def test_unknown_or_out_of_selected_scope_presence_is_not_absence(self):
        for presence in [None,{'cogent':'hub:'+H,'attention':'coglet:'+'ff'*32,'present':[],'limit':4}]:
            v=fixture();v['presence']=presence;self.put(v)
            self.assertFalse(self.live.snapshot()['topology']['presence']['known'])
    def test_malformed_target_records_raise_value_error_and_recover(self):
        good=fixture()['targets'][0]
        for bad in [None,1,1.5,True,'x',[],[good]]:
            for targets in [[bad],[good,bad]]:
                v=fixture();v['targets']=targets;self.put(v)
                with self.subTest(targets=targets),self.assertRaisesRegex(ValueError,'target record'):self.live.snapshot()
        self.put(fixture())
        self.assertTrue(self.live.snapshot()['topology']['presence']['known'])
    def test_malformed_presence_records_raise_value_error(self):
        for change in [{'attention':[]},{'attention':{}},{'present':[{}]},{'present':[[]]},{'present':['coglet:'+'ff'*32,{}]},{'limit':None},{'limit':'4'}]:
            v=fixture();v['presence'].update(change);self.put(v)
            with self.subTest(change=change),self.assertRaises(ValueError):self.live.snapshot()
        v=fixture();del v['presence']['limit'];self.put(v)
        with self.assertRaisesRegex(ValueError,'presence record'):self.live.snapshot()
    def test_stale_future_missing_invalid_duplicate_and_size_fail_closed(self):
        for change in [{'published_at':int(time.time())-10},{'published_at':int(time.time())+10},{'hub':'invalid'},{'targets':[]},{'error':'unavailable'}]:
            v=fixture();v.update(change);self.put(v)
            with self.subTest(change=change),self.assertRaises(ValueError):self.live.snapshot()
        for raw in ['{}','[]','null','{"version":1,"version":1}', 'x'*2100000]:
            self.path.write_text(raw)
            with self.subTest(raw=raw[:20]),self.assertRaises((ValueError,TypeError)):self.live.snapshot()
        self.path.unlink()
        with self.assertRaises(OSError):self.live.snapshot()
    def test_private_regular_owner_file_only_no_symlink_or_fifo(self):
        self.path.chmod(0o644)
        with self.assertRaises(ValueError):self.live.snapshot()
        self.path.unlink();self.path.symlink_to(BASE/'fixtures/demo.json')
        with self.assertRaises(OSError):self.live.snapshot()
        self.path.unlink();os.mkfifo(self.path,0o600)
        with self.assertRaises(ValueError):self.live.snapshot()
    def test_capability_and_origin_no_automatic_tail_receipts(self):
        with patch('server.Tail') as constructor:
            tail=constructor.return_value
            tail.read.return_value={'hex':'6869','from_offset':'0','next_offset':'2'}
            server=make_server(BASE/'fixtures/demo.json',0,live_export=self.path,coglet_cli='/startup/coglet',operator_socket='/startup/operator.sock')
            thread=threading.Thread(target=server.serve_forever);thread.start()
            try:
                origin=server.live_url.split('/#')[0];token=server.live_url.split('=')[1]
                for auth in [None,'Bearer wrong']:
                    headers={} if auth is None else {'Authorization':auth}
                    with self.assertRaises(HTTPError) as ctx:urlopen(Request(origin+'/live',headers=headers))
                    self.assertEqual(ctx.exception.code,403);ctx.exception.close()
                headers={'Authorization':'Bearer '+token}
                for _ in range(12):
                    with urlopen(Request(origin+'/live',headers=headers)) as r:self.assertEqual(r.status,200)
                tail.read.assert_not_called()
                body=json.dumps({'target':C,'from_offset':'0'}).encode()
                with self.assertRaises(HTTPError) as ctx:urlopen(Request(origin+'/tail',data=body,headers=headers))
                self.assertEqual(ctx.exception.code,403);ctx.exception.close()
                headers['Origin']=origin
                with urlopen(Request(origin+'/tail',data=body,headers=headers)) as r:self.assertEqual(json.load(r)['next_offset'],'2')
                tail.read.assert_called_once_with(C,D,'0')
                body=json.dumps({'target':'coglet:'+'00'*32,'from_offset':'0'}).encode()
                with self.assertRaises(HTTPError) as ctx:urlopen(Request(origin+'/tail',data=body,headers=headers))
                self.assertEqual(ctx.exception.code,503);ctx.exception.close()
                self.assertEqual(tail.read.call_count,1)
            finally:server.shutdown();thread.join();server.server_close()
    def test_tail_validates_cli_receipt_and_full_uint64_cursor(self):
        tail=Tail(Path(sys.executable).absolute(),self.path)
        for offset in ['-1','01',str(2**64),'1.0',1]:
            with self.subTest(offset=offset),self.assertRaises(ValueError):tail.read(C,D,offset)
        def process(args,**kwargs):
            self.assertNotIn('shell',kwargs)
            self.assertEqual(args[1:3],['attach','tail'])
            identifier=args[args.index('--operation-id')+1]
            value={'version':'local-2','op':'manage.tail_log','operation_id':identifier,'receipt':{'state':'applied'},'result':{'hex':'','next_offset':2**64-1}}
            kwargs['stdout'].write(json.dumps(value).encode())
            return type('Result',(),{'returncode':0})()
        with patch('tail.subprocess.run',side_effect=process):
            self.assertEqual(tail.read(C,D,str(2**64-1))['next_offset'],str(2**64-1))


if __name__=='__main__':unittest.main()
