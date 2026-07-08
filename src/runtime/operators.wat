;; rt/operators.wat -- holders for the operator PROTOCOL TYPES.
;;
;; The operator protocol-type singletons (OpPlus/OpEq/... as $Type values,
;; shape `type T1, T2: fn T1, T2: _`) are MINTED in std/operators.fnk (fink
;; owns generic-type construction) and pushed here via a per-op setter. This
;; module just holds each in a mutable global and hands it back on demand.
;;
;; Why per-op setters (not one positional setter): a single `set_all a, b, ..`
;; would silently mis-assign on any reorder/insert drift between the fink mint
;; list and the wat slot order. Naming the slot in the setter makes desync
;; impossible.
;;
;; Consumers: the operator cascade-miss path (rt/protocols.wat) reads the
;; matching global to `resolve <OpType>, a, b` for a type its hardcoded
;; cascade doesn't handle. A global is only READ on a miss (user type), which
;; can only happen after std/operators.fnk ran its setters, so the null case
;; is unreachable on the hot path; the getter still null-guards defensively.
;;
;; Setters are $Fn3 closures (called from fink as `rt_set_type_OpPlus OpX`);
;; getters are plain funcs for the wat-internal cascade.

(module

  (import "rt/types.wat" "Type" (type $Type (sub any)))
  (import "rt/apply.wat" "Closure" (type $Closure (sub any)))
  (import "rt/apply.wat" "Fn3" (type $Fn3 (func (param (ref null any) (ref null any) (ref null any)))))
  (import "rt/apply.wat" "Captures" (type $Captures (array (mut (ref null any)))))
  (import "rt/apply.wat" "args_head" (func $args_head (param (ref null any)) (result (ref any))))
  (import "rt/apply.wat" "args_tail" (func $args_tail (param (ref null any)) (result (ref null any))))
  (import "rt/apply.wat" "apply_1" (func $apply_1 (param (ref null any)) (param (ref null any)) (param (ref null any))))

  ;; -- OpPlus ------------------------------------------------------------
  (global $type_OpPlus (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpPlus_apply)
  (func $set_OpPlus_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpPlus (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpPlus X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpPlus_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpPlus_apply) (ref.null $Captures)))

  (func $rt_set_type_OpPlus (@pub) (result (ref any))
    (global.get $set_OpPlus_closure))

  ;; OpPlus() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpPlus (@pub) (result (ref null $Type))
    (global.get $type_OpPlus))
  ;; -- OpMinus ------------------------------------------------------------
  (global $type_OpMinus (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpMinus_apply)
  (func $set_OpMinus_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpMinus (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpMinus X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpMinus_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpMinus_apply) (ref.null $Captures)))

  (func $rt_set_type_OpMinus (@pub) (result (ref any))
    (global.get $set_OpMinus_closure))

  ;; OpMinus() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpMinus (@pub) (result (ref null $Type))
    (global.get $type_OpMinus))
  ;; -- OpMul ------------------------------------------------------------
  (global $type_OpMul (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpMul_apply)
  (func $set_OpMul_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpMul (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpMul X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpMul_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpMul_apply) (ref.null $Captures)))

  (func $rt_set_type_OpMul (@pub) (result (ref any))
    (global.get $set_OpMul_closure))

  ;; OpMul() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpMul (@pub) (result (ref null $Type))
    (global.get $type_OpMul))
  ;; -- OpDiv ------------------------------------------------------------
  (global $type_OpDiv (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpDiv_apply)
  (func $set_OpDiv_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpDiv (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpDiv X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpDiv_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpDiv_apply) (ref.null $Captures)))

  (func $rt_set_type_OpDiv (@pub) (result (ref any))
    (global.get $set_OpDiv_closure))

  ;; OpDiv() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpDiv (@pub) (result (ref null $Type))
    (global.get $type_OpDiv))
  ;; -- OpIntDiv ------------------------------------------------------------
  (global $type_OpIntDiv (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpIntDiv_apply)
  (func $set_OpIntDiv_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpIntDiv (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpIntDiv X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpIntDiv_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpIntDiv_apply) (ref.null $Captures)))

  (func $rt_set_type_OpIntDiv (@pub) (result (ref any))
    (global.get $set_OpIntDiv_closure))

  ;; OpIntDiv() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpIntDiv (@pub) (result (ref null $Type))
    (global.get $type_OpIntDiv))
  ;; -- OpRem ------------------------------------------------------------
  (global $type_OpRem (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRem_apply)
  (func $set_OpRem_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRem (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpRem X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRem_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRem_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRem (@pub) (result (ref any))
    (global.get $set_OpRem_closure))

  ;; OpRem() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRem (@pub) (result (ref null $Type))
    (global.get $type_OpRem))
  ;; -- OpIntMod ------------------------------------------------------------
  (global $type_OpIntMod (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpIntMod_apply)
  (func $set_OpIntMod_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpIntMod (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpIntMod X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpIntMod_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpIntMod_apply) (ref.null $Captures)))

  (func $rt_set_type_OpIntMod (@pub) (result (ref any))
    (global.get $set_OpIntMod_closure))

  ;; OpIntMod() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpIntMod (@pub) (result (ref null $Type))
    (global.get $type_OpIntMod))
  ;; -- OpDivMod ------------------------------------------------------------
  (global $type_OpDivMod (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpDivMod_apply)
  (func $set_OpDivMod_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpDivMod (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpDivMod X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpDivMod_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpDivMod_apply) (ref.null $Captures)))

  (func $rt_set_type_OpDivMod (@pub) (result (ref any))
    (global.get $set_OpDivMod_closure))

  ;; OpDivMod() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpDivMod (@pub) (result (ref null $Type))
    (global.get $type_OpDivMod))
  ;; -- OpPow ------------------------------------------------------------
  (global $type_OpPow (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpPow_apply)
  (func $set_OpPow_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpPow (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpPow X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpPow_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpPow_apply) (ref.null $Captures)))

  (func $rt_set_type_OpPow (@pub) (result (ref any))
    (global.get $set_OpPow_closure))

  ;; OpPow() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpPow (@pub) (result (ref null $Type))
    (global.get $type_OpPow))
  ;; -- OpEq ------------------------------------------------------------
  (global $type_OpEq (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpEq_apply)
  (func $set_OpEq_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpEq (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpEq X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpEq_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpEq_apply) (ref.null $Captures)))

  (func $rt_set_type_OpEq (@pub) (result (ref any))
    (global.get $set_OpEq_closure))

  ;; OpEq() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpEq (@pub) (result (ref null $Type))
    (global.get $type_OpEq))
  ;; -- OpNeq ------------------------------------------------------------
  (global $type_OpNeq (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpNeq_apply)
  (func $set_OpNeq_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpNeq (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpNeq X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpNeq_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpNeq_apply) (ref.null $Captures)))

  (func $rt_set_type_OpNeq (@pub) (result (ref any))
    (global.get $set_OpNeq_closure))

  ;; OpNeq() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpNeq (@pub) (result (ref null $Type))
    (global.get $type_OpNeq))
  ;; -- OpLt ------------------------------------------------------------
  (global $type_OpLt (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpLt_apply)
  (func $set_OpLt_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpLt (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpLt X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpLt_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpLt_apply) (ref.null $Captures)))

  (func $rt_set_type_OpLt (@pub) (result (ref any))
    (global.get $set_OpLt_closure))

  ;; OpLt() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpLt (@pub) (result (ref null $Type))
    (global.get $type_OpLt))
  ;; -- OpLte ------------------------------------------------------------
  (global $type_OpLte (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpLte_apply)
  (func $set_OpLte_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpLte (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpLte X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpLte_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpLte_apply) (ref.null $Captures)))

  (func $rt_set_type_OpLte (@pub) (result (ref any))
    (global.get $set_OpLte_closure))

  ;; OpLte() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpLte (@pub) (result (ref null $Type))
    (global.get $type_OpLte))
  ;; -- OpGt ------------------------------------------------------------
  (global $type_OpGt (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpGt_apply)
  (func $set_OpGt_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpGt (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpGt X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpGt_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpGt_apply) (ref.null $Captures)))

  (func $rt_set_type_OpGt (@pub) (result (ref any))
    (global.get $set_OpGt_closure))

  ;; OpGt() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpGt (@pub) (result (ref null $Type))
    (global.get $type_OpGt))
  ;; -- OpGte ------------------------------------------------------------
  (global $type_OpGte (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpGte_apply)
  (func $set_OpGte_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpGte (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpGte X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpGte_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpGte_apply) (ref.null $Captures)))

  (func $rt_set_type_OpGte (@pub) (result (ref any))
    (global.get $set_OpGte_closure))

  ;; OpGte() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpGte (@pub) (result (ref null $Type))
    (global.get $type_OpGte))
  ;; -- OpDisjoint ------------------------------------------------------------
  (global $type_OpDisjoint (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpDisjoint_apply)
  (func $set_OpDisjoint_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpDisjoint (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpDisjoint X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpDisjoint_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpDisjoint_apply) (ref.null $Captures)))

  (func $rt_set_type_OpDisjoint (@pub) (result (ref any))
    (global.get $set_OpDisjoint_closure))

  ;; OpDisjoint() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpDisjoint (@pub) (result (ref null $Type))
    (global.get $type_OpDisjoint))
  ;; -- OpAnd ------------------------------------------------------------
  (global $type_OpAnd (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpAnd_apply)
  (func $set_OpAnd_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpAnd (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpAnd X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpAnd_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpAnd_apply) (ref.null $Captures)))

  (func $rt_set_type_OpAnd (@pub) (result (ref any))
    (global.get $set_OpAnd_closure))

  ;; OpAnd() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpAnd (@pub) (result (ref null $Type))
    (global.get $type_OpAnd))
  ;; -- OpOr ------------------------------------------------------------
  (global $type_OpOr (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpOr_apply)
  (func $set_OpOr_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpOr (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpOr X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpOr_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpOr_apply) (ref.null $Captures)))

  (func $rt_set_type_OpOr (@pub) (result (ref any))
    (global.get $set_OpOr_closure))

  ;; OpOr() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpOr (@pub) (result (ref null $Type))
    (global.get $type_OpOr))
  ;; -- OpXor ------------------------------------------------------------
  (global $type_OpXor (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpXor_apply)
  (func $set_OpXor_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpXor (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpXor X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpXor_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpXor_apply) (ref.null $Captures)))

  (func $rt_set_type_OpXor (@pub) (result (ref any))
    (global.get $set_OpXor_closure))

  ;; OpXor() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpXor (@pub) (result (ref null $Type))
    (global.get $type_OpXor))
  ;; -- OpShl ------------------------------------------------------------
  (global $type_OpShl (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpShl_apply)
  (func $set_OpShl_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpShl (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpShl X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpShl_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpShl_apply) (ref.null $Captures)))

  (func $rt_set_type_OpShl (@pub) (result (ref any))
    (global.get $set_OpShl_closure))

  ;; OpShl() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpShl (@pub) (result (ref null $Type))
    (global.get $type_OpShl))
  ;; -- OpShr ------------------------------------------------------------
  (global $type_OpShr (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpShr_apply)
  (func $set_OpShr_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpShr (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpShr X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpShr_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpShr_apply) (ref.null $Captures)))

  (func $rt_set_type_OpShr (@pub) (result (ref any))
    (global.get $set_OpShr_closure))

  ;; OpShr() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpShr (@pub) (result (ref null $Type))
    (global.get $type_OpShr))
  ;; -- OpRotL ------------------------------------------------------------
  (global $type_OpRotL (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRotL_apply)
  (func $set_OpRotL_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRotL (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpRotL X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRotL_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRotL_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRotL (@pub) (result (ref any))
    (global.get $set_OpRotL_closure))

  ;; OpRotL() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRotL (@pub) (result (ref null $Type))
    (global.get $type_OpRotL))
  ;; -- OpRotR ------------------------------------------------------------
  (global $type_OpRotR (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRotR_apply)
  (func $set_OpRotR_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRotR (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpRotR X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRotR_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRotR_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRotR (@pub) (result (ref any))
    (global.get $set_OpRotR_closure))

  ;; OpRotR() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRotR (@pub) (result (ref null $Type))
    (global.get $type_OpRotR))
  ;; -- OpIn ------------------------------------------------------------
  (global $type_OpIn (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpIn_apply)
  (func $set_OpIn_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpIn (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpIn X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpIn_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpIn_apply) (ref.null $Captures)))

  (func $rt_set_type_OpIn (@pub) (result (ref any))
    (global.get $set_OpIn_closure))

  ;; OpIn() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpIn (@pub) (result (ref null $Type))
    (global.get $type_OpIn))
  ;; -- OpNotIn ------------------------------------------------------------
  (global $type_OpNotIn (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpNotIn_apply)
  (func $set_OpNotIn_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpNotIn (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpNotIn X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpNotIn_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpNotIn_apply) (ref.null $Captures)))

  (func $rt_set_type_OpNotIn (@pub) (result (ref any))
    (global.get $set_OpNotIn_closure))

  ;; OpNotIn() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpNotIn (@pub) (result (ref null $Type))
    (global.get $type_OpNotIn))
  ;; -- OpNot ------------------------------------------------------------
  (global $type_OpNot (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpNot_apply)
  (func $set_OpNot_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpNot (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpNot X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpNot_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpNot_apply) (ref.null $Captures)))

  (func $rt_set_type_OpNot (@pub) (result (ref any))
    (global.get $set_OpNot_closure))

  ;; OpNot() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpNot (@pub) (result (ref null $Type))
    (global.get $type_OpNot))
  ;; -- OpDot ------------------------------------------------------------
  (global $type_OpDot (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpDot_apply)
  (func $set_OpDot_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpDot (ref.cast (ref null $Type) (local.get $ty)))
    ;; return the stored type to cont (so `rt_set_type_OpDot X` yields X)
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpDot_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpDot_apply) (ref.null $Captures)))

  (func $rt_set_type_OpDot (@pub) (result (ref any))
    (global.get $set_OpDot_closure))

  ;; OpDot() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpDot (@pub) (result (ref null $Type))
    (global.get $type_OpDot))

  ;; -- OpRngExcl ------------------------------------------------------------
  (global $type_OpRngExcl (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRngExcl_apply)
  (func $set_OpRngExcl_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRngExcl (ref.cast (ref null $Type) (local.get $ty)))
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRngExcl_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRngExcl_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRngExcl (@pub) (result (ref any))
    (global.get $set_OpRngExcl_closure))

  ;; OpRngExcl() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRngExcl (@pub) (result (ref null $Type))
    (global.get $type_OpRngExcl))
  ;; -- OpRngIncl ------------------------------------------------------------
  (global $type_OpRngIncl (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRngIncl_apply)
  (func $set_OpRngIncl_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRngIncl (ref.cast (ref null $Type) (local.get $ty)))
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRngIncl_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRngIncl_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRngIncl (@pub) (result (ref any))
    (global.get $set_OpRngIncl_closure))

  ;; OpRngIncl() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRngIncl (@pub) (result (ref null $Type))
    (global.get $type_OpRngIncl))
  ;; -- OpRngFrom ------------------------------------------------------------
  (global $type_OpRngFrom (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpRngFrom_apply)
  (func $set_OpRngFrom_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpRngFrom (ref.cast (ref null $Type) (local.get $ty)))
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpRngFrom_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpRngFrom_apply) (ref.null $Captures)))

  (func $rt_set_type_OpRngFrom (@pub) (result (ref any))
    (global.get $set_OpRngFrom_closure))

  ;; OpRngFrom() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpRngFrom (@pub) (result (ref null $Type))
    (global.get $type_OpRngFrom))
  ;; -- OpEmpty ------------------------------------------------------------
  (global $type_OpEmpty (mut (ref null $Type)) (ref.null none))

  (elem declare func $set_OpEmpty_apply)
  (func $set_OpEmpty_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $ty (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $ty   (call $args_head (local.get $args)))
    (global.set $type_OpEmpty (ref.cast (ref null $Type) (local.get $ty)))
    (return_call $apply_1 (local.get $ctx) (local.get $ty) (local.get $cont)))

  (global $set_OpEmpty_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_OpEmpty_apply) (ref.null $Captures)))

  (func $rt_set_type_OpEmpty (@pub) (result (ref any))
    (global.get $set_OpEmpty_closure))

  ;; OpEmpty() -> the stored protocol type (wat-internal; cascade reads this).
  (func $OpEmpty (@pub) (result (ref null $Type))
    (global.get $type_OpEmpty))
)
