#include "MCPHostPlatform.h"
#include <errno.h>
#ifdef __APPLE__
#include <sys/acl.h>
#endif

int mcp_check_immutable_acl(int descriptor) {
#ifdef __APPLE__
    acl_t acl = acl_get_fd_np(descriptor, ACL_TYPE_EXTENDED);
    // Darwin returns ENOENT when an open file has no extended ACL. This is
    // descriptor-based, not a path lookup: other retrieval errors still deny.
    if (acl == NULL) return errno == ENOENT ? 0 : EIO;
    int rc = acl_valid(acl) == 0 ? 0 : EIO;
    if (rc == 0) {
        acl_entry_t entry;
        int cursor = ACL_FIRST_ENTRY;
        // macOS returns 0 per entry, -1/EINVAL at end (unlike Linux libacl).
        while (acl_get_entry(acl, cursor, &entry) == 0) {
            cursor = ACL_NEXT_ENTRY;
            acl_tag_t tag;
            if (acl_get_tag_type(entry, &tag) != 0) { rc = EIO; break; }
            // Even a non-write ALLOW entry may grant write-security/chown or
            // inherited authority. This intentionally conservative inventory
            // admits only empty/deny-only ACLs; do not equate W_OK with safety.
            if (tag != ACL_EXTENDED_DENY) { rc = EACCES; break; }
        }
        if (rc == 0 && errno != EINVAL) rc = EIO;
    }
    if (acl_free(acl) != 0 && rc == 0) rc = EIO;
    return rc;
#else
    (void)descriptor;
    return ENOTSUP;
#endif
}
