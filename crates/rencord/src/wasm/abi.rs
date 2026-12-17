/// Fuel a guest call may burn before wasmi traps it.
pub const FUEL_BUDGET: u64 = 10_000_000;

/// Pack a guest pointer and length into one `i64`: pointer in the high 32
/// bits, length in the low 32 bits.
pub fn pack_ptr_len(ptr: u32, len: u32) -> i64 {
    (((ptr as u64) << 32) | len as u64) as i64
}

/// Split a value made by [`pack_ptr_len`] back into `(ptr, len)`.
pub fn unpack_ptr_len(packed: i64) -> (u32, u32) {
    let bits = packed as u64;
    ((bits >> 32) as u32, bits as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_unpacks_a_pointer_and_length() {
        assert_eq!(unpack_ptr_len(pack_ptr_len(0, 0)), (0, 0));
        assert_eq!(unpack_ptr_len(pack_ptr_len(1234, 5678)), (1234, 5678));
        assert_eq!(unpack_ptr_len(pack_ptr_len(u32::MAX, u32::MAX)), (u32::MAX, u32::MAX));
    }
}
