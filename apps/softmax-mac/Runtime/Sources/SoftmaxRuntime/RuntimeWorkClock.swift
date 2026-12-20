import Darwin
import Foundation

/// Same-host metadata from the app's inherited helper channel. This is not a
/// cross-host peer offset, a lease or authority to read a WAL.
struct RuntimeWorkClockMapping: Equatable, Sendable {
    let runtimeUS: UInt64
    let continuousUS: UInt64

    func runtime(at continuous: UInt64) throws -> UInt64 {
        guard continuous >= continuousUS else { throw HostFailure("Runtime clock sample rolled back") }
        let (value, overflow) = runtimeUS.addingReportingOverflow(continuous - continuousUS)
        guard !overflow else { throw HostFailure("Runtime clock sample overflow") }
        return value
    }
}

/// The helper uses exactly this Darwin continuous clock, including sleep. Do not
/// substitute DispatchTime uptime or wall time for this paired native sample.
func runtimeContinuousMicros() throws -> UInt64 {
    var scale = mach_timebase_info_data_t()
    guard mach_timebase_info(&scale) == KERN_SUCCESS, scale.numer > 0, scale.denom > 0 else {
        throw HostFailure("Continuous clock unavailable")
    }
    let product = mach_continuous_time().multipliedFullWidth(by: UInt64(scale.numer))
    let divisor = UInt64(scale.denom) * 1_000
    guard product.high < divisor else { throw HostFailure("Continuous clock overflow") }
    return divisor.dividingFullWidth(product).quotient
}
