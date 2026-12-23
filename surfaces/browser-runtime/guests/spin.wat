;; Hostile guest: never returns. Fuel ends its step. Division is slow for the
;; one unit it costs, so with a large enough budget the page's time limit
;; comes first.
(module
  (memory (export "memory") 1 1)
  (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
    (local $x i64)
    (local.set $x (i64.const 0x7fffffffffffff1))
    (loop $forever
      (local.set $x (i64.or (i64.const 0x700000000000001)
        (i64.div_u (i64.const 0x7ffffffffffffff1) (i64.div_u (i64.const 0x7ffffffffffffff3)
          (i64.or (i64.const 1) (i64.div_u (i64.const 0x7ffffffffffffff5) (local.get $x)))))))
      (br $forever))
    i32.const 0))
