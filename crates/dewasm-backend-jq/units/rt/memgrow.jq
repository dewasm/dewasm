# requires: rt/zeros
# `memory.grow`: `.[7]` holds [M, DELTA]; the slot after the memory holds its page limit.
# The new pages are appended through a slice of length 0, which jq extends in place.
# The memory stops at 4096 pages, `MAX_PAGES` in the backend, as wasm allows.
# The result is the old size in pages, or -1, in `.[1]`.
def rt_memgrow:
  .[7] as [$M, $delta]
  | ((.[$M] | length) / 16384) as $pages
  | if $pages + $delta > .[$M + 1] or $pages + $delta > 4096 then setpath([1]; 4294967295)
    elif $delta == 0 then setpath([1]; $pages)
    else
      ($pages * 16384) as $end
      | setpath([$M, {"start": $end, "end": $end}]; rt_zeros($delta * 16384))
      | setpath([1]; $pages)
    end;
