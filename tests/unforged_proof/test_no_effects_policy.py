"""LOCAL exact-byte source audit binding regressions, not hosted proof."""
import unittest
from no_effects_policy import compute_pins, selected_digest, verify_delta_audit, verify_files

class SourceAuditTests(unittest.TestCase):
    def test_exact_reviewed_bytes(self):
        import hashlib
        files={'src/a.rs':b'recorded only'}
        pins={p:hashlib.sha256(b).hexdigest() for p,b in files.items()}
        self.assertEqual(verify_files(files,pins),pins)
    def test_added_deleted_or_changed_source_refuses(self):
        import hashlib
        pins={'src/a.rs':hashlib.sha256(b'recorded only').hexdigest()}
        for files in ({},{'src/a.rs':b'changed'},{'src/a.rs':b'recorded only','src/new.rs':b'new'}):
            with self.subTest(files=files),self.assertRaisesRegex(ValueError,'source audit'):
                verify_files(files,pins)
    def test_invalid_pin_cannot_waive_audit(self):
        for pins in ({},{'src/a.rs':'yes'},{'src/a.rs':True}):
            with self.subTest(pins=pins),self.assertRaises(ValueError):verify_files({'src/a.rs':b'x'},pins)

class DeltaAuditTests(unittest.TestCase):
    """Qualification-time delta audit: churn needs no main pin PR, but every byte needs approval."""
    SRC='a'*40
    def setUp(self):
        import hashlib,json
        self.h=lambda b:hashlib.sha256(b).hexdigest()
        self.base={'src/a.rs':self.h(b'a'),'src/b.rs':self.h(b'b'),'src/gone.rs':self.h(b'g')}
        self.base_raw=json.dumps(dict(version=1,files=self.base)).encode()
        self.files={'src/a.rs':b'a2','src/b.rs':b'b','src/new.rs':b'n'}
        current=compute_pins(self.files)
        self.audit=dict(version=1,source=self.SRC,base_manifest_sha256=self.h(self.base_raw),
            selected_sha256=selected_digest(current),changed={'src/a.rs':self.h(b'a2')},
            added={'src/new.rs':self.h(b'n')},removed=['src/gone.rs'],reviewer='sa-independent',verdict='approve')
    def test_exact_approved_delta_accepts_current_pins(self):
        self.assertEqual(verify_delta_audit(self.files,self.base_raw,self.audit,self.SRC),compute_pins(self.files))
    def test_unreviewed_byte_or_entry_refuses(self):
        for files in ({**self.files,'src/b.rs':b'b2'},{**self.files,'src/extra.rs':b'x'},
                      {k:v for k,v in self.files.items() if k!='src/new.rs'},{**self.files,'src/gone.rs':b'g'}):
            with self.subTest(files=sorted(files)),self.assertRaisesRegex(ValueError,'source audit'):
                verify_delta_audit(files,self.base_raw,self.audit,self.SRC)
    def test_audit_binding_and_approval_refuse(self):
        mutants=[dict(verdict='pending'),dict(reviewer=' '),dict(source='b'*40),dict(base_manifest_sha256='0'*64),
                 dict(selected_sha256='0'*64),dict(removed=['src/gone.rs','src/gone.rs']),dict(changed={}),
                 dict(added={'src/new.rs':'0'*64}),dict(version=2)]
        for m in mutants:
            with self.subTest(m=m),self.assertRaisesRegex(ValueError,'source audit'):
                verify_delta_audit(self.files,self.base_raw,{**self.audit,**m},self.SRC)
        extra={**self.audit,'waiver':True}
        with self.assertRaisesRegex(ValueError,'schema'):verify_delta_audit(self.files,self.base_raw,extra,self.SRC)
        with self.assertRaisesRegex(ValueError,'different source'):verify_delta_audit(self.files,self.base_raw,self.audit,'b'*40)
    def test_matching_baseline_needs_no_delta_audit(self):
        files={'src/a.rs':b'a','src/b.rs':b'b','src/gone.rs':b'g'}
        with self.assertRaisesRegex(ValueError,'unnecessary'):verify_delta_audit(files,self.base_raw,self.audit,self.SRC)
        self.assertEqual(verify_files(files,self.base),self.base)

if __name__=='__main__':unittest.main()
