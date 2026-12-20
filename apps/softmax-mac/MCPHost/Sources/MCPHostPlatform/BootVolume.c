#include "MCPHostPlatform.h"
#include <errno.h>
#ifdef __APPLE__
#include <sys/mount.h>
#include <string.h>
#endif

int mcp_check_boot_volume(int descriptor) {
#ifdef __APPLE__
    struct statfs system, data, actual;
    // Fixed, OS-owned boot mount points, not a path/config-supplied allowlist.
    // Both must be the supported APFS boot layout. No removable/FUSE/image mount
    // becomes trusted merely by presenting root-owned read-only inode metadata.
    if (statfs("/", &system) != 0 || statfs("/System/Volumes/Data", &data) != 0 ||
        fstatfs(descriptor, &actual) != 0) return EIO;
    if (!(system.f_flags & MNT_ROOTFS) || strcmp(system.f_mntonname, "/") != 0 ||
        strcmp(data.f_mntonname, "/System/Volumes/Data") != 0 ||
        strcmp(system.f_fstypename, "apfs") != 0 || strcmp(data.f_fstypename, "apfs") != 0)
        return EACCES;
    if ((actual.f_fsid.val[0] == system.f_fsid.val[0] && actual.f_fsid.val[1] == system.f_fsid.val[1]) ||
        (actual.f_fsid.val[0] == data.f_fsid.val[0] && actual.f_fsid.val[1] == data.f_fsid.val[1])) return 0;
    return EACCES;
#else
    (void)descriptor;
    return ENOTSUP;
#endif
}
