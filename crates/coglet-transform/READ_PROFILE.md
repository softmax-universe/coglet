# r3-scalar-nan-read-v1

Opt-in transform profile for ABI 1.2 staged reads. It has exactly the scalar
NaN rewrite, feature limits and WASI subset of `r3-scalar-nan-v1`, adding only
`coglet_v0.read: (i32, i32) -> i32`. `db` and combined DB/read are unsupported.
The default profile remains unchanged. Digest records retain this distinct profile
identity and this document digest; they are not publication credentials.
Trusted publication and native runtime execution remain denied until their
source-pinning, recorded-input and durable pending/reply integration is qualified.
