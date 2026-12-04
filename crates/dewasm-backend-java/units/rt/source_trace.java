// The source positions of `error`'s frames in the generated file, innermost first.
// The file is this one, found next to the compiled classes or the source the launcher ran.
// A frame takes the nearest `// file:line` marker above it in its own method.
// A method declaration or a line at column 0 ends the search.
// A frame with no marker there, such as one in this runtime, is left out.
static java.util.List<String> source_trace(Throwable error) {
    java.util.List<String> trace = new java.util.ArrayList<>();
    String file = new Throwable().getStackTrace()[0].getFileName();
    java.util.List<String> lines;
    try {
        Class<?> self = java.lang.invoke.MethodHandles.lookup().lookupClass();
        java.nio.file.Path at = java.nio.file.Path.of(
            self.getProtectionDomain().getCodeSource().getLocation().toURI());
        java.nio.file.Path dir = java.nio.file.Files.isDirectory(at) ? at : at.getParent();
        lines = java.nio.file.Files.readAllLines(dir.resolve(file));
    } catch (Exception e) {
        return trace;
    }
    java.util.regex.Pattern marker = java.util.regex.Pattern.compile("\\s+// (.+):(\\d+)");
    java.util.regex.Pattern head = java.util.regex.Pattern.compile(
        "\\S.*|\\s*(?!else\\b|return\\b|new\\b|throw\\b)"
            + "(?:(?:static|private|final)\\s+)*[\\w.<>\\[\\]]+\\s+[\\w$]+\\(.*\\)\\s*\\{");
    for (StackTraceElement frame : error.getStackTrace()) {
        if (!file.equals(frame.getFileName())) {
            continue;
        }
        for (int i = frame.getLineNumber() - 1; i >= 0 && i < lines.size(); i--) {
            String line = lines.get(i);
            java.util.regex.Matcher m = marker.matcher(line);
            if (m.matches()) {
                String at = m.group(1) + ":" + m.group(2);
                trace.add("    at " + frame.getMethodName() + " (" + at + ")");
                break;
            }
            if (head.matcher(line).matches()) {
                break;
            }
        }
    }
    return trace;
}
