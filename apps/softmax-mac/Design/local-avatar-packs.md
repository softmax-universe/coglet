# Local avatar packs

In Settings → Avatar, **Choose Local Pack…** selects an exported v1 folder
(`pack.json` and its named bundled meshes). This is an explicit person-facing
local import, not a connection to a maker's private store. The maker's existing
`--export` command in [the callable guide](../../../skills/avatar-maker/CALLABLE.md)
produces this input. No remote storage, Cogent selection route, download, upload,
second face, microphone or entitlement is added. This keeps the universal app's
adapters separate from authoring and storage authority.

The app validates the selected folder, copies a bounded manifest and only trusted
bundled geometry into a new private local snapshot, and validates again. It saves
that snapshot's opaque ID and five-part choice independently of the existing
bear/color preferences and appearance sync. A missing saved component stays saved:
`AvatarPack.bind` resolves colors to original, behavior to idle, style to original
and outfit to none; a missing avatar or refused snapshot draws the bundled choice.
**Use Bundled Appearance** restores the unchanged bundled preferences. Retired
snapshots are removed after their readers release them. Temporary BearKit resource
folders are removed when their session is torn down, including cancelled loads.
Import/load errors do not erase the saved choice or overwrite a working face.

Supported rendering is the bundled avatar, checked partial color overlay and
checked idle behavior. Looping behaviors use `setState`; non-looping ones use
`play` once on entering idle, returning to bundled idle. Listening, speaking,
thinking and other live states keep their existing behavior. Reduce Motion and
capture stillness suppress custom idle behavior. No claim of all-five-part
rendering: `Binding.style` and `Binding.outfit` remain checked data only.

## Missing renderer contract

BearKit still needs trusted plush/clay material variants selected by
`Binding.style`, and a rigid-accessory draw path consuming `Binding.outfit`'s
vertices/triangles, palette role and attachment parent transform. It must apply
`point.at + offset + vertex * scale`, follow the chest/hip/headc parent, handle
occlusion/shadows and resource retirement, and qualify fits/clipping across
avatars and motion. It must not hide baked clothing or admit new body geometry.
Those renderer capabilities are not simulated by changing a palette role.

## try-on-the-mac

Native/Metal execution, the XcodeGen bundle, folder-picker accessibility/layout,
real Reduce Motion, cancellation during import, switching packs during speech,
restart restoration and visual color/behavior checks require Mac qualification.
The PR requests `mac-ci`; Linux cross-compilation and portable filesystem tests
are not a native runtime or installed-app pass. No release or installation is
performed by this change.
