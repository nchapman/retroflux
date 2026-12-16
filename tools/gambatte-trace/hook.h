// Private hook for the pinned libgambatte instrumented build only.
void trace_fetch(unsigned long ticks, unsigned pc, unsigned opcode, unsigned sp,
                 unsigned a, unsigned f, unsigned b, unsigned c, unsigned d,
                 unsigned e, unsigned h, unsigned l);

void trace_rebase(unsigned long before, unsigned long after);

enum class BusKind : unsigned char { Fetch = 0, Read = 1, Write = 2 };
void trace_bus(unsigned long ticks, unsigned address, unsigned data, BusKind kind);

// Wrap the CPU call sites, not Memory itself (also used by other engines).
// Capture the address before the destination register can change it.
template<bool high = false, class Memory>
unsigned trace_read(Memory &memory, unsigned address, unsigned long ticks,
                    BusKind kind = BusKind::Read) {
    const unsigned data = high ? memory.ff_read(address, ticks) : memory.read(address, ticks);
    trace_bus(ticks, high ? 0xFF00 + address : address, data, kind);
    return data;
}

template<bool high = false, class Memory>
void trace_write(Memory &memory, unsigned address, unsigned data, unsigned long ticks) {
    if (high) memory.ff_write(address, data, ticks);
    else memory.write(address, data, ticks);
    trace_bus(ticks, high ? 0xFF00 + address : address, data, BusKind::Write);
}
