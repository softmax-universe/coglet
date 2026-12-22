;; Hostile guest: never returns. Only fuel can end its step.
(module
  (memory (export "memory") 1 1)
  (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
    (loop $forever (br $forever)) i32.const 0))
