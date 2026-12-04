# The source positions of `error`'s frames in the generated file at `path`, innermost first.
# A frame takes the nearest `# file:line` marker above it in its own function.
# No line of a function body is at column 0, so a `def` line or a line at column 0 ends the search.
# A frame with no marker there, such as one in this runtime, is left out.
@staticmethod
def source_trace(error, path):
    import re
    import traceback

    with open(path, encoding="utf-8") as f:
        lines = f.read().splitlines()
    trace = []
    for frame in traceback.extract_tb(error.__traceback__):
        if frame.filename != path:
            continue
        for line in reversed(lines[: frame.lineno]):
            m = re.fullmatch(r"\s+# (.+):(\d+)", line)
            if m:
                trace.append("    at %s (%s:%s)" % (frame.name, m[1], m[2]))
                break
            if re.match(r"\S|\s*def ", line):
                break
    trace.reverse()
    return trace
