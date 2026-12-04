# The source positions of the last trap's frames in the generated file at $1, innermost first.
# The standalone main wraps `rt_trap` to record the call stack of a trap.
# `TRAP_LINES` holds its `BASH_LINENO`, and `TRAP_FUNCS` its `FUNCNAME`.
# Frame k is line `TRAP_LINES[k - 1]` in function `TRAP_FUNCS[k]`; frame 0 is the wrapper.
# A frame takes the nearest `# file:line` marker above it in its own function.
# No line of a function body is at column 0, so a line at column 0 ends the search.
# A frame with no marker there, such as one in this runtime, is left out.
rt_source_trace() {
  local -a lines
  local k i line
  mapfile -t lines < "$1"
  for (( k = 1; k < ${#TRAP_FUNCS[@]}; k++ )); do
    for (( i = TRAP_LINES[k - 1] - 1; i >= 0; i-- )); do
      line=${lines[i]}
      if [[ $line =~ ^[[:space:]]+#\ (.+):([0-9]+)$ ]]; then
        echo "    at ${TRAP_FUNCS[k]} (${BASH_REMATCH[1]}:${BASH_REMATCH[2]})"
        break
      fi
      [[ $line =~ ^[^[:space:]] ]] && break
    done
  done
  return 0
}
