# requires: wasi/StringListGet
def wasi_environ_get: .[1] as [$M, $p, $b] | wasi_StringListGet(.[3].env | if . == null then [] else . end; $M; $p; $b);
