# The source positions of `error`'s frames in the generated file at `path`, innermost first.
# A frame takes the nearest `# file:line` marker above it in its own function.
# No line of a function body is at column 0, so a `def` line or a line at column 0 ends the search.
# A frame with no marker there, such as one in this runtime, is left out.
def source_trace(error, path)
  lines = File.readlines(path, chomp: true)
  error.backtrace_locations.filter_map do |loc|
    next unless loc.path == path

    i = loc.lineno
    while (i -= 1) >= 0
      line = lines[i]
      if (m = /\A\s+# (.+):(\d+)\z/.match(line))
        break "    at #{loc.base_label} (#{m[1]}:#{m[2]})"
      end
      break if /\A(\S|\s*def )/.match?(line)
    end
  end
end
