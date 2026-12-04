(module
  (import "coglet_v0" "read" (func $read (param i32 i32) (result i32)))
  (import "coglet_v0" "db" (func (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1 2)
  (data (i32.const 100) "abc")
  (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
  (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
    i32.const 100 i32.const 3 call $read))
