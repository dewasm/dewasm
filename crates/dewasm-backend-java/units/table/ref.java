// requires: rt/trap
// The entry a `call_indirect` calls, after the checks wasm makes on it.
// The type string is a structural key, not a module-local type index.
Rt.Funcref ref(int index, String ty) {
    if (index < 0 || index >= slots.length) {
        Rt.trap("undefined element");
    }
    Rt.Funcref f = slots[index];
    if (f == null) {
        Rt.trap("uninitialized element");
    }
    if (!f.ty.equals(ty)) {
        Rt.trap("indirect call type mismatch");
    }
    return f;
}
