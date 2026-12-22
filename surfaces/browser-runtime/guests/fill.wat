;; Hostile guest: spends little fuel and much time, because one memory.fill
;; costs one unit whatever its length. The page's watchdog has to end it.
(module
  (memory (export "memory") 1 1)
  (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
    (loop $forever
      (memory.fill (i32.const 0) (i32.const 1) (i32.const 65536))
      (br $forever))
    i32.const 0))
