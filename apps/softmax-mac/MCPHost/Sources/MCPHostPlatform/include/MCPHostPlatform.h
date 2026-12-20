#ifndef MCP_HOST_PLATFORM_H
#define MCP_HOST_PLATFORM_H
#include <spawn.h>
#include <stdint.h>
// Returns a posix_spawn error code; caller must not spawn on failure.
int mcp_spawn_reset_mach_ports(posix_spawnattr_t *attributes);
// Dedicated helper startup only: permanently drop legacy registered rights.
int mcp_host_drop_registered_ports(void);
// Refuse spawn if any registered send right could be inherited.
int mcp_spawn_check_registered_ports(void);
// Empty or deny-only native ACL required; all failures deny inventory admission.
int mcp_check_immutable_acl(int descriptor);
// Only the mounted boot System/Data volumes, never user-controlled mounts.
int mcp_check_boot_volume(int descriptor);
// Returns 1 only for a reciprocal Unix stream held by peer_pid on macOS.
int mcp_peer_owns_socket(int descriptor, int peer_pid);
// Dedicated helper only: call once, before any potentially blocking app auth.
int mcp_parent_watchdog_start(int descriptor);
// After consuming and validating the launch frame, arm its absolute uptime
// cutoff (CLOCK_UPTIME_RAW on macOS) and revoke on any further inbound data.
void mcp_parent_watchdog_arm(uint64_t deadline);
int mcp_parent_watchdog_cancelled(void);
#endif
