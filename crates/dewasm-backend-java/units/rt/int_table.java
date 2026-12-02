// A table of state numbers, parsed once from a comma-separated decimal list.
// A class initializer holds at most 64KB of bytecode, and an array literal adds bytecode per entry.
static int[] int_table(String list) {
    String[] parts = list.split(",");
    int[] table = new int[parts.length];
    for (int i = 0; i < parts.length; i++) {
        table[i] = Integer.parseInt(parts[i]);
    }
    return table;
}
