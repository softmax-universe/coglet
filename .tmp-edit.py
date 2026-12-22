import json
from pathlib import Path

def sub(path, old, new, count=1):
    p = Path(path)
    s = p.read_text()
    assert s.count(old) == count, (path, old, s.count(old))
    p.write_text(s.replace(old, new))

schema = "docs/adr/local-operator/operator.schema.json"
sub(schema, '{"$ref": "#/$defs/response2"}],', '{"$ref": "#/$defs/response2"}, {"$ref": "#/$defs/request3"}, {"$ref": "#/$defs/response3"}],')
new = r'''    "op3": {"enum": ["conversation.send", "conversation.reply.get"]},
    "conversation-send-params": {
      "type": "object", "additionalProperties": false, "required": ["kind", "payload"],
      "properties": {"kind": {"enum": ["messaging.chat_message", "messaging.chat_send"]}, "payload": {"type": "object"}},
      "description": "ADR-0058: the pinned messaging catalog validates the payload at admission."
    },
    "conversation-reply-params": {
      "type": "object", "additionalProperties": false, "required": ["request_id"],
      "properties": {"request_id": {"$ref": "#/$defs/id"}}
    },
    "conversation-reply-result": {
      "type": "object", "additionalProperties": false, "required": ["receipts"],
      "properties": {"receipts": {"type": "array", "maxItems": 16, "items": {
        "type": "object", "additionalProperties": false, "required": ["request_id", "delivered"],
        "properties": {"request_id": {"$ref": "#/$defs/id"}, "delivered": {"type": "boolean"}, "message_id": {"type": "string", "minLength": 1}}
      }}}
    },
    "request3": {
      "type": "object", "additionalProperties": false,
      "required": ["version", "operation_id", "op", "timeout_ms", "params"],
      "properties": {
        "version": {"const": "local-3"}, "operation_id": {"$ref": "#/$defs/id"},
        "op": {"$ref": "#/$defs/op3"}, "timeout_ms": {"type": "integer", "minimum": 1, "maximum": 300000},
        "params": {"type": "object"}
      },
      "oneOf": [
        {"properties": {"op": {"const": "conversation.send"}, "params": {"$ref": "#/$defs/conversation-send-params"}}},
        {"properties": {"op": {"const": "conversation.reply.get"}, "params": {"$ref": "#/$defs/conversation-reply-params"}}}
      ]
    },
    "response3": {
      "type": "object", "additionalProperties": false,
      "required": ["version", "operation_id", "op", "receipt", "result", "error"],
      "properties": {
        "version": {"const": "local-3"}, "operation_id": {"$ref": "#/$defs/id"}, "op": {"$ref": "#/$defs/op3"},
        "receipt": {"oneOf": [{"$ref": "#/$defs/receipt"}, {"type": "null"}]},
        "result": {}, "error": {"oneOf": [{"$ref": "#/$defs/error"}, {"type": "null"}]}
      },
      "oneOf": [
        {"properties": {"receipt": {"type": "null"}, "result": {"type": "null"}, "error": {"$ref": "#/$defs/error"}}},
        {
          "properties": {"receipt": {"$ref": "#/$defs/receipt"}, "error": {"type": "null"}},
          "if": {"properties": {"receipt": {"properties": {"state": {"const": "applied"}}}}},
          "then": {
            "oneOf": [
              {"properties": {"op": {"const": "conversation.send"}, "result": {"type": "null"}}},
              {"properties": {"op": {"const": "conversation.reply.get"}, "result": {"$ref": "#/$defs/conversation-reply-result"}}}
            ]
          },
          "else": {"properties": {"result": {"type": "null"}}}
        }
      ]
    },
'''
sub(schema, '    "id": {"$ref": "../../../spec/messages/common.schema.json#/$defs/correlation-id"},\n', new + '    "id": {"$ref": "../../../spec/messages/common.schema.json#/$defs/correlation-id"},\n')
json.loads(Path(schema).read_text())

checker = "docs/adr/local-operator/check_schema.py"
sub(checker, 'scope = "ADR-0048 memory-only schema"', '''if "--memory-only" not in sys.argv:
    applied = {"operation_id": ID, "state": "applied", "step": 1, "error": None}
    received = {"receipts": [{"request_id": ID, "delivered": True, "message_id": "m-1"}]}
    for op, value, good, wrong in [
        ("conversation.send", {"kind": "messaging.chat_send", "payload": {}}, None, received),
        ("conversation.reply.get", {"request_id": ID}, received, None),
    ]:
        request = {"version": "local-3", "operation_id": ID, "op": op, "timeout_ms": 1000, "params": value}
        check(request, True)
        for field, replacement in [("op", "conversation.map"), ("version", "local-1"), ("timeout_ms", 0), ("actor", TARGET)]:
            bad = copy.deepcopy(request)
            bad[field] = replacement
            check(bad, False)
        for extra in ["source", "owner", "actor", "uid"]:
            bad = copy.deepcopy(request)
            bad["params"][extra] = "x"
            check(bad, False)
        response = {"version": "local-3", "operation_id": ID, "op": op, "receipt": applied, "result": good, "error": None}
        check(response, True)
        bad = copy.deepcopy(response)
        bad["result"] = wrong
        check(bad, False)
        check({"version": "local-3", "operation_id": ID, "op": op, "receipt": None, "result": None, "error": error}, True)
    check({"version": "local-3", "operation_id": ID, "op": "conversation.send", "timeout_ms": 1000, "params": {"kind": "messaging.chat_receipt", "payload": {}}}, False)
    check({"version": "local-3", "operation_id": ID, "op": "conversation.reply.get", "receipt": applied, "result": {"receipts": received["receipts"] * 17}, "error": None}, False)
scope = "ADR-0048 memory-only schema"''')

sub("crates/coglet-hub/README.md", "New installations keep shared Authority tables in `kernel.db`.", '''### Conversation ingress (ADR-0058, `local-3`)

Only the installed Work host serves `local-3`, and only in a build with
`installed-work-host,private-ownership-foundation`. The hub daemon's
`operator.sock` refuses it. The protected host configuration takes one optional
`conversation` object, which a trusted local admin writes:

```json
{"conversation":{"socket_dir":"/var/lib/coglet/conversation","uid":1000,
"owner":"coglet:OWNER_64_HEX_ID","source":"surface:DEDICATED_64_HEX_ID",
"actor":"PROVISIONED_ACTOR"}}
```

`uid` must equal the service UID and `socket_dir` must be an existing mode-0700
directory that it owns. The socket is `conversation.sock`. No operation creates
or changes the mapping, and without it there is no socket. `owner` is a dedicated
installed coglet whose runtime target pins the Babybear messaging catalog.
`source` must not be a device, a peer or a Work target source.

`conversation.send` takes `kind` (`messaging.chat_message` or
`messaging.chat_send`) and `payload`. An `applied` receipt means the event was
recorded in the owner's WAL. It does not mean processed or delivered. Retrying
the same operation ID returns that receipt without a second admission. A queued
event that no step has attempted is discarded when the host stops or restarts,
the source session disconnects, a newer grant epoch is installed for the source,
or the grant expires. The grant lasts 365 days; restart the host before then. A
restart does not re-send a discarded event: send it again under a new operation
ID.

Admission records the service UID as person `service-uid:UID` and peer
`unix-peer-uid:UID`, and this host as node `device:ID`. None of these names a
human or a paired device.

`conversation.reply.get` takes `request_id` and returns at most 16
`messaging.chat_receipt` payloads recorded from the mapped source, newest first.
It returns no reply text. This host emits no `chat_receipt` and no production
producer exists, so the list is empty until one is approved.

New installations keep shared Authority tables in `kernel.db`.''')

adr = "docs/adr/0058-babybear-conversation-placement.md"
sub(adr, '''- Status: Accepted for placement only (option 1); not implemented. Reply text,\n  the reply producer and the meaning of a send receipt remain open.''', '''- Status: Accepted for placement only (option 1); implemented in the installed\n  Work host, not deployed. Reply text, the reply producer and the meaning of a\n  send receipt remain open. Configuration and behavior are in the\n  [hub README](../../crates/coglet-hub/README.md#conversation-ingress-adr-0058-local-3).''')

tests = "crates/coglet-hub/src/installed_work/conversation/tests.rs"
sub(tests, "assert_eq!(call(&config, send).await.unwrap(), reply);", "assert_eq!(call(&config, send.clone()).await.unwrap(), reply);")
sub(tests, '''    server.shutdown().await;\n    assert_eq!(queued(&handler), 0);\n''', '''    server.shutdown().await;\n    assert_eq!(queued(&handler), 0);\n\n    // A restarted host returns the retained receipt and admits nothing again.\n    let server = Server::start(config.clone(), handler.clone(), store, &peers)\n        .await\n        .unwrap();\n    assert_eq!(call(&config, send).await.unwrap(), reply);\n    assert_eq!(queued(&handler), 0);\n    server.shutdown().await;\n''')
sub(tests, '''        assert_eq!(queued(&handler), 1);\n    })\n''', '''        assert_eq!(queued(&handler), 1);\n        // A newer grant epoch for the source discards what was queued.\n        let _newer = owner.open().unwrap();\n        assert_eq!(queued(&handler), 0);\n    })\n''')
