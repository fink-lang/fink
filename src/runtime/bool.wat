;; Bool -- the `bool` intrinsic type singleton.
;;
;; A boolean has no struct rep: it is a bare i31ref, false = i31(0), true =
;; i31(1) (see rt/symbols.wat -- the i31 space is shared with tagged symbols,
;; whose 3-bit tag 0b010 sits past the two bool words). So `bool` carries no
;; runtime module of its own beyond this singleton; the value<->type bridge is
;; a VALUE test (`ref.test i31` + word in {0,1}), not a `ref.test` against a
;; struct type -- is_instance (rt/types.wat) has the dedicated arm.

(module

  (import "rt/types.wat" "Type" (type $Type (sub any)))
  (import "rt/types.wat" "new_unit_type"
    (func $new_unit_type (param (ref i31)) (result (ref $Type))))

  ;; ---- Intrinsic type singleton ----
  ;;
  ;; `$type_BoolType` holds the `bool` type-singleton, reifying `bool` as a
  ;; first-class `$Type` (guard / match arm). Registered in the module (start).
  ;;
  ;; NAME: the reserved `bool` symbol -- id 1 -> word (1 << 3) | 0b010 = 10. MUST
  ;; equal reserved_symbol_word("bool") in src/passes/wasm/link.rs.
  (global $type_BoolType (mut (ref null $Type)) (ref.null none))

  (func $register_BoolType (@pub)
    (if (ref.is_null (global.get $type_BoolType))
      (then
        (global.set $type_BoolType
          (call $new_unit_type (ref.i31 (i32.const 10)))))))

  ;; BoolType() -> the `bool` type-singleton as a $Type. The crossing symbol:
  ;; imported into std/bool.fnk as `bool` (userland imports the TYPE), and into
  ;; rt/types.wat for the is_instance bridge (i31-value membership test).
  (func $BoolType (@pub) (result (ref $Type))
    (ref.as_non_null (global.get $type_BoolType)))
)
