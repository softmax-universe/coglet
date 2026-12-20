# Retired hub/0 Git transfer cases

ADR-0031 removed the Git wire control plane without aliases. These 16 case files
are preserved byte-for-byte from main f7a334693646ae8ff9b0b1438855b419cffaed9b,
previously under `conformance/hub/`. They are outside current suite discovery;
no registry advertises them as current executable coverage.

The runtime archive-integrity guard reads the four observation authorization
inputs here explicitly, alongside its crate-owned historical signed log snapshot.
Neither that integrity check nor these files restores an export method.
Current manage patch/tail tests use their own payloads and persistence oracles.
