# requires: rt/LinkError
# IMPORTS maps a module name to a dictionary from names to values, or to a function of a name.
# A function import is a function, a global a one-element list, a table a list.
# A memory is a dictionary with the blob as `data` and its page limit as `max`.
# The result is `v:none` when the import is missing; `null` counts as missing.
def Rt_Import(imports: dict<any>, module: string, name: string, kind: string): any
  if !has_key(imports, module)
    return v:none
  endif
  var Provider: any = imports[module]
  var Value: any = v:none
  if type(Provider) == v:t_func
    Value = call(Provider, [name])
  elseif type(Provider) == v:t_dict
    Value = get(Provider, name, v:none)
  endif
  if type(Value) == v:t_none
    return v:none
  endif
  var t = type(Value)
  var ok = kind == 'func' ? t == v:t_func
    : kind == 'global' ? t == v:t_list && len(Value) == 1
    : kind == 'memory' ? t == v:t_dict && has_key(Value, 'data')
    : t == v:t_list
  if !ok
    Rt_LinkError('incompatible import type for ' .. module .. '.' .. name)
  endif
  return Value
enddef
