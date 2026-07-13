;; Start -- runtime bootstrap.
;;
;; Owns the module's single `(start)`. A wasm module has exactly one start
;; function, and all `rt/*.wat` merge into one module, so this file is the
;; sole owner: it runs once at instantiation, before the host invokes the
;; entry module's wrapper export -- the hook for runtime setup that must happen
;; before any user code.
;;
;; So far that is registering the built-in type singletons (str, int, float), so
;; a guard/match on them resolves against a live $Type.

(module

  (import "rt/str.wat"   "register_StrType"   (func $register_StrType))
  (import "rt/int.wat"   "register_IntType"   (func $register_IntType))
  (import "rt/float.wat" "register_FloatType" (func $register_FloatType))
  (import "rt/bool.wat"  "register_BoolType"  (func $register_BoolType))
  (import "rt/set.wat"   "register_SetType"   (func $register_SetType))
  (import "rt/types.wat" "register_RecType"   (func $register_RecType))
  (import "rt/types.wat" "register_TupleType" (func $register_TupleType))
  (import "rt/range.wat" "register_RangeTypes" (func $register_RangeTypes))

  (func $:bootstrap
    (call $register_StrType)
    (call $register_IntType)
    (call $register_FloatType)
    (call $register_BoolType)
    (call $register_SetType)
    (call $register_RecType)
    (call $register_TupleType)
    (call $register_RangeTypes))

  (start $:bootstrap)
)
