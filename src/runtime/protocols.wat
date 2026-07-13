;; Operator implementations — CPS functions for arithmetic, comparison, and logic.
;;
;; Each operator follows the CPS calling convention:
;;   (func $op_plus (param $ctx ...) (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
;;     ;; unbox args, compute, box result, tail-call _apply([result], cont)
;;   )
;;
;; Type conventions:
;;   - Numbers: $Num struct (f64 field)
;;   - Booleans: i31ref (0 = false, 1 = true)
;;   - Continuation dispatch via _apply (imported from dispatch module)
;;
;; These are the phase-0 implementations operating on concrete types.
;; Protocol-based overloading (future) will replace these with dispatch
;; through user-defined protocol implementations.
;;
;; ctx convention (2026-05-16): every op_* takes $ctx as the first param.
;; Every op_* in this file FORWARDS $ctx to its cont (via list_apply_N).
;; What it does NOT do is consult $ctx for dispatch — type dispatch is
;; purely by `ref.test` on $a, and the per-type kernels in num/set/int/
;; float/list/dict are pure compute (no user-callbacks reachable), so we
;; don't pass ctx down into them either. The (param $ctx ...) line in
;; each op_* is marked `;; TODO ctx: not consulted` as a reminder: when
;; user-defined protocol impls land, this is the boundary where dispatch
;; must start consulting ctx (e.g. for ctx-scoped operator overrides).

(module

  ;; Type imports
  (import "rt/num.wat"      "Num"         (type $Num         (sub any)))
  (import "rt/int.wat"      "Int"         (type $Int         (sub any)))
  (import "rt/int.wat"      "I64"         (type $I64         (sub any)))
  (import "rt/float.wat"    "F64"         (type $F64         (sub any)))
  (import "rt/str.wat"      "Str"         (type $Str         (sub any)))
  (import "rt/list.wat"     "List"        (type $List        (sub any)))
  ;; Pull rt/math.wat into the link DAG. rt/protocols doesn't call any
  ;; math primitive directly; this import exists so the linker includes
  ;; math.wat (and its fink-callable accessors) in the merge set.
  (import "rt/math.wat"     "abs_f64"
    (func $_link_math_anchor (param (ref $F64)) (result (ref $F64))))
  ;; Same anchor pattern for rt/types.wat: codegen calls `new_type`
  ;; directly (resolved via the runtime func-name table), so the module
  ;; must be in the link DAG even though no runtime module dispatches to it.
  (import "rt/types.wat"     "new_type"
    (func $_link_types_anchor
      (param (ref null any)) (param i32) (param i32) (param (ref null any))))
  (import "rt/types.wat"     "Type"         (type $Type         (sub any)))
  (import "rt/types.wat"     "Union"        (type $Union        (sub $Type)))
  (import "rt/types.wat"     "Enum"         (type $Enum         (sub $Type)))
  (import "rt/types.wat"     "FnType"       (type $FnType       (sub $Type)))
  (import "rt/types.wat"     "RecType"      (type $RecType      (sub $Type)))
  (import "rt/types.wat"     "TupleType"    (type $TupleType    (sub $Type)))
  ;; True iff a $Type is a GENERIC (applying it binds type-params -> a concrete
  ;; type). A generic rec-type may be destructured positionally; a concrete one
  ;; may not (see the $Type arm of guard_apply).
  (import "rt/types.wat"     "is_generic_type"
    (func $is_generic_type (param (ref null any)) (result i32)))
  ;; Host panic with a PanicReason wire code (ir.rs). Tagged/positional
  ;; destructure flavour mismatches trap with a user-facing message.
  (import "rt/interop.wat"   "panic"        (func $panic (param i32)))
  (import "rt/types.wat"     "enum_cases"
    (func $enum_cases (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat"     "union_eq"
    (func $union_eq (param (ref $Union)) (param (ref $Union)) (result i32)))
  (import "rt/types.wat"     "Inst"         (type $Inst         (sub any)))
  (import "rt/types.wat"     "Rec"          (type $Rec_inst     (sub $Inst)))
  (import "rt/types.wat"     "Tuple"        (type $Tuple_inst   (sub $Inst)))
  ;; Normalize a record to its $Dict payload: a `{}` is a $Rec (new type system)
  ;; wrapping a $Dict, so operator cascades that br_on_cast $Dict feed the value
  ;; through this first -- a $Rec yields its payload, a bare $Dict passes through.
  (import "rt/types.wat"     "rec_payload"  (func $rec_payload (param (ref null any)) (result (ref any))))
  (import "rt/types.wat"     "tup_payload"  (func $tup_payload (param (ref null any)) (result (ref any))))
  (import "rt/types.wat"     "is_range"     (func $is_range (param (ref null any)) (result i32)))
  (import "rt/types.wat"     "project_base_rec"   (func $project_base_rec   (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat"     "project_base_tuple" (func $project_base_tuple (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat"     "inst_eq"
    (func $inst_eq (param (ref $Inst)) (param (ref $Inst)) (result i32)))
  (import "rt/types.wat"     "inst_payload"
    (func $inst_payload (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat"     "is_instance"
    (func $is_instance (param (ref null any)) (param (ref null any)) (result i32)))
  (import "rt/types.wat"     "is_union_member"
    (func $is_union_member (param (ref null any)) (param (ref null any)) (result i32)))
  (import "rt/types.wat"     "project_inst"
    (func $project_inst (param (ref null any)) (param (ref null any)) (result (ref null any))))
  (import "rt/dict.wat"     "Dict"         (type $Dict         (sub any)))
  (import "rt/set.wat"      "Set"         (type $Set         (sub any)))

  ;; Func imports — list helpers
  (import "rt/apply.wat" "apply_0" (func $apply_0 (;apply-ctx;) (param (ref null any)) (param $cont (ref null any))))
  (import "rt/apply.wat" "apply_1" (func $apply_1 (;apply-ctx;) (param (ref null any)) (param $val (ref null any)) (param $cont (ref null any))))
  (import "rt/apply.wat" "apply_2_vals" (func $apply_2_vals (;apply-ctx;) (param (ref null any)) (param (ref null any)) (param (ref null any)) (param (ref null any))))
  (import "rt/apply.wat" "make_guard_branch"
    (func $make_guard_branch (param (ref null any)) (param (ref any)) (param (ref any)) (param (ref null any)) (result (ref $Closure))))
  (import "rt/apply.wat" "Closure" (type $Closure (sub any)))
  (import "rt/apply.wat" "op_eq"  (func $clos_op_eq  (param (ref $Closure)) (param (ref $Closure)) (result i32)))
  (import "rt/apply.wat" "op_neq" (func $clos_op_neq (param (ref $Closure)) (param (ref $Closure)) (result i32)))
  (import "rt/list.wat" "op_empty"
    (func $list_op_empty (param $val (ref null any)) (result i32)))
  (import "rt/list.wat" "empty" (func $list_empty (result (ref $List))))
  (import "rt/list.wat" "prepend"
    (func $list_prepend (param $head (ref any)) (param $tail (ref $List)) (result (ref $List))))
  (import "rt/list.wat" "seq_pop"
    (func $list_seq_pop (param $ctx (ref null any)) (param $cursor (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))))
  (import "rt/list.wat" "seq_pop_back"
    (func $list_seq_pop_back (param $ctx (ref null any)) (param $cursor (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))))
  (import "rt/list.wat" "seq_prepend"
    (func $list_seq_prepend (param $ctx (ref null any)) (param $val (ref null any)) (param $list (ref null any)) (param $cont (ref null any))))
  (import "rt/list.wat" "seq_concat"
    (func $list_seq_concat (param $ctx (ref null any)) (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))))

  ;; Protocol-registry primitives: the $Fn3 ABI (register/resolve are $Fn3
  ;; closures), args-list accessors, type-id extraction, packed-key boxing,
  ;; and dict get/put over the registry rec.
  (import "rt/apply.wat" "Fn3" (type $Fn3 (func (param (ref null any) (ref null any) (ref null any)))))
  (import "rt/apply.wat" "Captures" (type $Captures (array (mut (ref null any)))))
  (import "rt/apply.wat" "args_head" (func $args_head (param (ref null any)) (result (ref any))))
  (import "rt/apply.wat" "args_tail" (func $args_tail (param (ref null any)) (result (ref null any))))
  (import "rt/apply.wat" "args_empty" (func $args_empty (result (ref any))))
  (import "rt/apply.wat" "args_prepend" (func $args_prepend (param (ref any)) (param (ref any)) (result (ref any))))
  (import "rt/apply.wat" "apply_3" (func $apply_3 (param (ref null any)) (param (ref null any)) (param (ref null any))))
  (import "rt/types.wat" "type_arena_id" (func $type_arena_id (param (ref null any)) (result i32)))
  (import "rt/types.wat" "type_id_of" (func $type_id_of (param (ref null any)) (result i32)))
  (import "rt/types.wat" "get_type" (func $get_type (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat" "fn_param_type_id" (func $fn_param_type_id (param (ref null any)) (param i32) (result i32)))
  (import "rt/types.wat" "tag_fn" (func $tag_fn (param (ref null any)) (param (ref null any)) (result (ref any))))
  (import "rt/int.wat" "_box_i64" (func $box_i64 (param i64) (result (ref $I64))))
  (import "rt/dict.wat" "get" (func $dict_get (param (ref null any)) (param (ref eq)) (result (ref null eq))))
  (import "rt/dict.wat" "get_any" (func $dict_get_any (param (ref null any)) (param (ref null any)) (result (ref null any))))
  (import "rt/list.wat" "list_head" (func $list_head (param (ref $List)) (result (ref any))))
  (import "rt/list.wat" "list_tail" (func $list_tail (param (ref $List)) (result (ref $List))))
  (import "rt/list.wat" "is_empty" (func $list_is_empty (param (ref $List)) (result i32)))
  (import "rt/apply.wat" "ctx_user" (func $ctx_user (param (ref null any)) (result (ref null any))))
  (import "rt/operators.wat" "OpPlus" (func $OpPlus (result (ref null any))))
  (import "rt/operators.wat" "OpMinus" (func $OpMinus (result (ref null any))))
  (import "rt/operators.wat" "OpMul" (func $OpMul (result (ref null any))))
  (import "rt/operators.wat" "OpDiv" (func $OpDiv (result (ref null any))))
  (import "rt/operators.wat" "OpIntDiv" (func $OpIntDiv (result (ref null any))))
  (import "rt/operators.wat" "OpRem" (func $OpRem (result (ref null any))))
  (import "rt/operators.wat" "OpIntMod" (func $OpIntMod (result (ref null any))))
  (import "rt/operators.wat" "OpPow" (func $OpPow (result (ref null any))))
  (import "rt/operators.wat" "OpDivMod" (func $OpDivMod (result (ref null any))))
  (import "rt/operators.wat" "OpRotL" (func $OpRotL (result (ref null any))))
  (import "rt/operators.wat" "OpRotR" (func $OpRotR (result (ref null any))))
  (import "rt/operators.wat" "OpShl" (func $OpShl (result (ref null any))))
  (import "rt/operators.wat" "OpShr" (func $OpShr (result (ref null any))))
  (import "rt/operators.wat" "OpAnd" (func $OpAnd (result (ref null any))))
  (import "rt/operators.wat" "OpOr" (func $OpOr (result (ref null any))))
  (import "rt/operators.wat" "OpXor" (func $OpXor (result (ref null any))))
  (import "rt/operators.wat" "OpLt" (func $OpLt (result (ref null any))))
  (import "rt/operators.wat" "OpLte" (func $OpLte (result (ref null any))))
  (import "rt/operators.wat" "OpGt" (func $OpGt (result (ref null any))))
  (import "rt/operators.wat" "OpGte" (func $OpGte (result (ref null any))))
  (import "rt/operators.wat" "OpDisjoint" (func $OpDisjoint (result (ref null any))))
  (import "rt/operators.wat" "OpEq" (func $OpEq (result (ref null any))))
  (import "rt/operators.wat" "OpNeq" (func $OpNeq (result (ref null any))))
  (import "rt/operators.wat" "OpIn" (func $OpIn (result (ref null any))))
  (import "rt/operators.wat" "OpNotIn" (func $OpNotIn (result (ref null any))))
  (import "rt/operators.wat" "OpDot" (func $OpDot (result (ref null any))))
  (import "rt/operators.wat" "OpEmpty" (func $OpEmpty (result (ref null any))))
  (import "rt/operators.wat" "OpNot" (func $OpNot (result (ref null any))))
  (import "rt/dict.wat" "_rec_set_any" (func $rec_set_any (param (ref null any)) (param (ref eq)) (param (ref eq)) (result (ref $Dict))))

  ;; Func imports — set ops
  (import "rt/set.wat" "op_plus"     (func $set_op_plus     (param $b (ref $Set)) (result (ref $Set))))
  (import "rt/set.wat" "op_minus"    (func $set_op_minus    (param $b (ref $Set)) (result (ref $Set))))
  (import "rt/set.wat" "op_eq"       (func $set_op_eq       (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_disjoint" (func $set_op_disjoint (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_lt"       (func $set_op_lt       (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_lte"      (func $set_op_lte      (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_gt"       (func $set_op_gt       (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_gte"      (func $set_op_gte      (param $b (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_and"      (func $set_op_and      (param $b (ref $Set)) (result (ref $Set))))
  (import "rt/set.wat" "op_or"       (func $set_op_or       (param $b (ref $Set)) (result (ref $Set))))
  (import "rt/set.wat" "op_xor"      (func $set_op_xor      (param $b (ref $Set)) (result (ref $Set))))
  (import "rt/set.wat" "op_in"       (func $set_op_in       (param $set (ref $Set)) (param $key (ref eq)) (result i32)))
  (import "rt/set.wat" "op_notin"    (func $set_op_notin    (param $set (ref $Set)) (param $key (ref eq)) (result i32)))
  (import "rt/set.wat" "op_empty"    (func $set_op_empty    (result i32)))
  (import "rt/set.wat" "seq_pop"     (func $set_seq_pop     (param $ctx (ref null any)) (param $cursor (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))))

  ;; Func imports — int ops
  ;; Numeric ops — all routed through num.wat (the numeric dispatcher).
  (import "rt/num.wat" "op_plus"   (func $num_op_plus   (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_minus"  (func $num_op_minus  (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_mul"    (func $num_op_mul    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_div"    (func $num_op_div    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_eq"     (func $num_op_eq     (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_neq"    (func $num_op_neq    (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_lt"     (func $num_op_lt     (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_lte"    (func $num_op_lte    (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_gt"     (func $num_op_gt     (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_gte"    (func $num_op_gte    (param (ref $Num)) (param (ref $Num)) (result i32)))
  (import "rt/num.wat" "op_intdiv" (func $num_op_intdiv (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_rem"    (func $num_op_rem    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_intmod" (func $num_op_intmod (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_pow"    (func $num_op_pow    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_divmod" (func $num_op_divmod (param (ref $Num)) (param (ref $Num)) (result (ref $List))))
  (import "rt/num.wat" "op_rotl"   (func $num_op_rotl   (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_rotr"   (func $num_op_rotr   (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_not"    (func $num_op_not    (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_and"    (func $num_op_and    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_or"     (func $num_op_or     (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_xor"    (func $num_op_xor    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_shl"    (func $num_op_shl    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))
  (import "rt/num.wat" "op_shr"    (func $num_op_shr    (param (ref $Num)) (param (ref $Num)) (result (ref $Num))))

  ;; Func imports — str ops
  (import "rt/str.wat" "op_eq"  (func $str_op_eq  (param (ref $Str)) (result i32)))
  (import "rt/str.wat" "op_dot" (func $str_op_dot (param (ref null any)) (param (ref null any)) (param (ref null any)) (param (ref null any))))

  ;; Func imports — dict ops
  (import "rt/dict.wat" "op_in"     (func $dict_op_in     (param (ref $Dict)) (param (ref eq)) (result i32)))
  (import "rt/dict.wat" "op_not_in" (func $dict_op_notin  (param (ref $Dict)) (param (ref eq)) (result i32)))
  (import "rt/dict.wat" "rec_deep_eq" (func $rec_deep_eq  (param (ref null any)) (param (ref null any)) (result i32)))
  (import "rt/list.wat" "list_deep_eq" (func $list_deep_eq (param (ref null any)) (param (ref null any)) (result i32)))
  (import "rt/range.wat" "range_deep_eq" (func $range_deep_eq (param (ref any)) (param (ref any)) (result i32)))
  (import "rt/dict.wat" "op_empty"  (func $dict_op_empty  (param (ref null any)) (result i32)))
  (import "rt/dict.wat" "op_dot"    (func $dict_op_dot    (param (ref null any)) (param (ref null any)) (param (ref null any)) (param (ref null any))))
  (import "rt/list.wat" "op_dot"    (func $list_op_dot    (param (ref null any)) (param (ref null any)) (param (ref null any)) (param (ref null any))))

  ;; Func imports — range ops
  (import "rt/range.wat" "op_in"     (func $range_op_in     (param (ref $I64)) (param (ref any)) (result i32)))
  (import "rt/range.wat" "op_not_in" (func $range_op_not_in (param (ref $I64)) (param (ref any)) (result i32)))

  ;; Func imports — interop (host bridge)
  ;; ctx-aware: each leading (ref null any) is the caller's $Ctx.

  ;; =========================================================================
  ;; Arithmetic: unbox two $Num, f64 op, box result → _apply([result], cont)
  ;; =========================================================================

  (func $op_plus (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — union
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $set_op_plus
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))
        (local.get $cont)))

    ;; $Num add (the built-in fast path).
    (if (ref.test (ref $Num) (local.get $a))
      (then
        (return_call $apply_1
          (local.get $ctx)
          (call $num_op_plus
            (ref.cast (ref $Num) (local.get $a))
            (ref.cast (ref $Num) (local.get $b)))
          (local.get $cont))))

    ;; Cascade miss (a user type): dispatch through the OpPlus registry.
    ;; Apply the resolved impl to (a, b) with our own cont: apply_3's args
    ;; list is [cont, a, b] (cont is the head, real args follow).
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpPlus) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then
        (return_call $apply_3
          (call $args_prepend (ref.as_non_null (local.get $cont))
            (call $args_prepend (ref.as_non_null (local.get $a))
              (call $args_prepend (ref.as_non_null (local.get $b)) (call $args_empty))))
          (local.get $ctx)
          (local.get $impl))))

    ;; No impl: fall through to the $Num cast (traps with a type error).
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_plus
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_minus (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — difference
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $set_op_minus
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpMinus registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpMinus) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then
        (return_call $apply_3
          (call $args_prepend (ref.as_non_null (local.get $cont))
            (call $args_prepend (ref.as_non_null (local.get $a))
              (call $args_prepend (ref.as_non_null (local.get $b)) (call $args_empty))))
          (local.get $ctx)
          (local.get $impl))))

    ;; Default: $Num sub
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_minus
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_mul (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpMul) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_mul
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_div (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpDiv) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_div
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  ;; =========================================================================
  ;; Integer arithmetic: unbox $Num → f64 → i64, op, i64 → f64 → box
  ;; =========================================================================

  (func $op_intdiv (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpIntDiv) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_intdiv
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_rem (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpRem) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_rem
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_intmod (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpIntMod) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_intmod
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_pow (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpPow) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_pow
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_divmod (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpDivMod) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_divmod
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_rotl (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpRotL) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_rotl
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  (func $op_rotr (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpRotR) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_rotr
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  ;; =========================================================================
  ;; Comparison: unbox two $Num, f64 compare → i31ref (0/1)
  ;; =========================================================================

  ;; Direct-style deep equality. Used by HAMT for key comparison.
  ;;   i31ref  → ref.eq (identity — fine for small ints and booleans)
  ;;   $Num    → f64.eq
  ;;   $Str → str_op_eq
  (func $deep_eq (@pub)
    (param $a (ref eq)) (param $b (ref eq)) (result i32)

    ;; Try $Num — strict subtype match.
    ;;   1 !== 1.0 (different concrete subtypes never equal even if
    ;;   numerically equivalent). HAMT keys are strict; arithmetic
    ;;   operators may still coerce via num.wat's op_eq dispatcher.
    (block $not_num
      (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref eq) (ref $Num)
            (local.get $a))))
      (drop)
      (if (i32.xor
            (ref.test (ref $F64) (local.get $a))
            (ref.test (ref $F64) (local.get $b)))
        (then (return (i32.const 0))))
      (if (i32.xor
            (ref.test (ref $Int) (local.get $a))
            (ref.test (ref $Int) (local.get $b)))
        (then (return (i32.const 0))))
      (return (call $num_op_eq
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))))

    ;; Try $Str
    (block $not_str
      (block $is_str (result (ref $Str))
        (br $not_str
          (br_on_cast $is_str (ref eq) (ref $Str)
            (local.get $a))))
      (return (call $str_op_eq
        (ref.cast (ref $Str) (local.get $b)))))

    ;; Symbols are tagged i31 words: identity is whole-word ref.eq (same id ->
    ;; same word; a symbol never equals a bool, whose words are 0/1). Handled by
    ;; the ref.eq fallback below -- no symbol-specific arm.

    ;; Try $Rec / $Dict — structural compare. A `{}` record is a $Rec (new type
    ;; system) wrapping a $Dict; rec_deep_eq unwraps either operand. Both sides
    ;; must be record-shaped (a $Rec or a bare $Dict).
    (if (i32.or (ref.test (ref $Rec_inst) (local.get $a)) (ref.test (ref $Dict) (local.get $a)))
      (then
        (if (i32.eqz (i32.or
              (ref.test (ref $Rec_inst) (local.get $b))
              (ref.test (ref $Dict) (local.get $b))))
          (then (return (i32.const 0))))
        (return (call $rec_deep_eq (local.get $a) (local.get $b)))))

    ;; A range (a $Tuple of a Range flavour) -- structural compare per flavour.
    ;; MUST precede the general $Tuple arm below (a range IS a typed tuple, but
    ;; range equality is flavour-aware, not positional-list equality).
    (if (call $is_range (local.get $a))
      (then
        (if (i32.eqz (call $is_range (local.get $b)))
          (then (return (i32.const 0))))
        (return (call $range_deep_eq (local.get $a) (local.get $b)))))

    ;; Try $Tuple / $List — structural compare. A `[...]` is a $Tuple (new type
    ;; system) wrapping a $List; list_deep_eq unwraps either operand. Both sides
    ;; must be tuple-shaped (a $Tuple or a bare $List).
    (if (i32.or (ref.test (ref $Tuple_inst) (local.get $a)) (ref.test (ref $List) (local.get $a)))
      (then
        (if (i32.eqz (i32.or
              (ref.test (ref $Tuple_inst) (local.get $b))
              (ref.test (ref $List) (local.get $b))))
          (then (return (i32.const 0))))
        (return (call $list_deep_eq (local.get $a) (local.get $b)))))

    ;; Try $Set — structural compare via set's own op_eq. If b is not a
    ;; $Set, not equal.
    (block $not_set
      (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref eq) (ref $Set)
            (local.get $a))))
      (drop)
      (if (i32.eqz (ref.test (ref $Set) (local.get $b)))
        (then (return (i32.const 0))))
      (return (call $set_op_eq
        (ref.cast (ref $Set) (local.get $a))
        (ref.cast (ref $Set) (local.get $b)))))

    ;; Fallback: ref.eq (i31ref, other GC types)
    (ref.eq (local.get $a) (local.get $b)))

  ;; Polymorphic ==: dispatch on $a's type.
  ;;   $Num    → f64.eq
  ;;   $Str    → str_op_eq
  ;;   $Set    → set:op_eq
  ;;
  ;; TODO: protocols.wat should be a pure dispatcher -- each arm should
  ;; call the type's own op_eq impl, which then decides how to compare
  ;; (it may call deep_eq, or compare fields directly). The $Set arm does
  ;; this correctly (-> set:op_eq). The $Dict / $List / $Range arms instead
  ;; call protocols-local _rec_eq / _list_eq / _range_eq kernels that hold
  ;; the ref.eq / mixed-type / deep_eq logic here -- that comparison logic
  ;; belongs in dict.wat / list.wat / range.wat as those types' op_eq
  ;; impls, with these arms reduced to a single dispatch call. Same applies
  ;; to op_neq below. (deep_eq's per-type arms are already correct: they
  ;; dispatch to each type's deep_eq impl.)
  (func $op_eq (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $a_str (ref $Str))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Num
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref null any) (ref $Num)
            (local.get $a)))))
      ;; $a is $Num — cast $b and compare
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $num_op_eq
          (local.get $a_num)
          (ref.cast (ref $Num) (local.get $b))))
        (local.get $cont)))

    ;; Try $Str
    (block $not_str
      (local.set $a_str
        (block $is_str (result (ref $Str))
        (br $not_str
          (br_on_cast $is_str (ref null any) (ref $Str)
            (local.get $a)))))
      ;; $a is $Str — cast $b and call str_op_eq
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $str_op_eq
          (local.get $a_str)
          (ref.cast (ref $Str) (local.get $b))))
        (local.get $cont)))

    ;; Try $Set
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_eq
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; i31ref (booleans, small ints) — ref.eq identity
    (block $not_i31
      (drop
        (block $is_i31 (result (ref i31))
          (br $not_i31
            (br_on_cast $is_i31 (ref null any) (ref i31)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (ref.eq
          (ref.cast (ref i31) (local.get $a))
          (ref.cast (ref i31) (local.get $b))))
        (local.get $cont)))

    ;; Try $Closure -- delegate to apply.wat which owns closure equality.
    (block $not_clos
      (drop
        (block $is_clos (result (ref $Closure))
          (br $not_clos
            (br_on_cast $is_clos (ref null any) (ref $Closure)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $clos_op_eq
          (ref.cast (ref $Closure) (local.get $a))
          (ref.cast (ref $Closure) (local.get $b))))
        (local.get $cont)))

    ;; Try $Dict — structural. ref.eq short-circuits identical recs; a
    ;; non-Rec b is never equal (mixed-type == is false, not a trap).
    (block $not_rec
      (drop
        (block $is_rec (result (ref $Dict))
          (br $not_rec
            (br_on_cast $is_rec (ref null any) (ref $Dict)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $_rec_eq (local.get $a) (local.get $b)))
        (local.get $cont)))

    ;; Try $List — structural, positional. Same kernel shape as $Dict.
    (block $not_list
      (drop
        (block $is_list (result (ref $List))
          (br $not_list
            (br_on_cast $is_list (ref null any) (ref $List)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $_list_eq (local.get $a) (local.get $b)))
        (local.get $cont)))

    ;; A range (a $Tuple of a Range flavour) -- structural, flavour-aware. MUST
    ;; precede the $Inst arm (a range IS a typed tuple, but range == is not the
    ;; generic nominal inst_eq).
    (if (call $is_range (local.get $a))
      (then (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $_range_eq (local.get $a) (local.get $b)))
        (local.get $cont))))

    ;; Try $Inst (typed instances $Rec/$Tuple) — nominal + structural eq,
    ;; delegated to types.wat's inst_eq.
    (block $not_inst
      (drop
        (block $is_inst (result (ref $Inst))
          (br $not_inst
            (br_on_cast $is_inst (ref null any) (ref $Inst)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (if (result i32) (ref.test (ref $Inst) (local.get $b))
            (then (call $inst_eq
              (ref.cast (ref $Inst) (local.get $a))
              (ref.cast (ref $Inst) (local.get $b))))
            (else (i32.const 0))))
        (local.get $cont)))

    ;; Try $Union — STRUCTURAL set equality (a union references types, it has
    ;; no identity; same member set = equal). MUST precede the $Type arm since
    ;; $Union <: $Type. Mixed-type b → false.
    (block $not_union
      (drop
        (block $is_union (result (ref $Union))
          (br $not_union
            (br_on_cast $is_union (ref null any) (ref $Union)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (if (result i32) (ref.test (ref $Union) (local.get $b))
            (then (call $union_eq
              (ref.cast (ref $Union) (local.get $a))
              (ref.cast (ref $Union) (local.get $b))))
            (else (i32.const 0))))
        (local.get $cont)))

    ;; Try $Type (and its non-union subtypes $Enum/$RecType/...) — IDENTITY
    ;; equality. type/enum OWN their identity (each declaration is distinct);
    ;; two refs to the same type are equal, distinct types differ. Mixed → false.
    (block $not_type
      (drop
        (block $is_type (result (ref $Type))
          (br $not_type
            (br_on_cast $is_type (ref null any) (ref $Type)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (if (result i32) (ref.test (ref $Type) (local.get $b))
            (then (ref.eq
              (ref.cast (ref eq) (local.get $a))
              (ref.cast (ref eq) (local.get $b))))
            (else (i32.const 0))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpEq registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpEq) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; Record equality kernel shared by op_eq / op_neq.
  ;;   ref.eq    → identical allocation, equal
  ;;   b non-Rec → not equal (mixed-type)
  ;;   else      → structural rec_deep_eq
  ;; (A hash-inequality fast-reject slots between ref.eq and rec_deep_eq
  ;; once records carry a content hash; today the hash is stubbed to 0.)
  (func $_rec_eq (param $a (ref null any)) (param $b (ref null any)) (result i32)
    (if (ref.eq
          (ref.cast (ref eq) (local.get $a))
          (ref.cast (ref eq) (local.get $b)))
      (then (return (i32.const 1))))
    ;; b must be record-shaped ($Rec or bare $Dict); rec_deep_eq unwraps either.
    (if (i32.eqz (i32.or
          (ref.test (ref $Rec_inst) (local.get $b))
          (ref.test (ref $Dict) (local.get $b))))
      (then (return (i32.const 0))))
    (call $rec_deep_eq (local.get $a) (local.get $b)))

  ;; List equality kernel shared by op_eq / op_neq.
  ;;   ref.eq     → identical allocation, equal
  ;;   b non-List → not equal (mixed-type)
  ;;   else       → structural list_deep_eq
  (func $_list_eq (param $a (ref null any)) (param $b (ref null any)) (result i32)
    (if (ref.eq
          (ref.cast (ref eq) (local.get $a))
          (ref.cast (ref eq) (local.get $b)))
      (then (return (i32.const 1))))
    ;; b must be tuple-shaped (a $Tuple `[...]` or a bare $List); list_deep_eq
    ;; unwraps either operand.
    (if (i32.eqz (i32.or
          (ref.test (ref $Tuple_inst) (local.get $b))
          (ref.test (ref $List) (local.get $b))))
      (then (return (i32.const 0))))
    (call $list_deep_eq (local.get $a) (local.get $b)))

  ;; Range equality kernel shared by op_eq / op_neq.
  ;;   ref.eq      → identical allocation, equal
  ;;   b non-Range → not equal (mixed-type)
  ;;   else        → structural range_deep_eq
  (func $_range_eq (param $a (ref null any)) (param $b (ref null any)) (result i32)
    (if (ref.eq
          (ref.cast (ref eq) (local.get $a))
          (ref.cast (ref eq) (local.get $b)))
      (then (return (i32.const 1))))
    ;; b must also be a range (a $Tuple of a Range flavour), else not equal.
    (if (i32.eqz (call $is_range (local.get $b)))
      (then (return (i32.const 0))))
    (call $range_deep_eq
      (ref.as_non_null (local.get $a))
      (ref.as_non_null (local.get $b))))

  ;; Polymorphic !=: dispatch on $a's type.
  ;;   $Num    → f64.ne
  ;;   $Str    → !str_op_eq
  ;;   $Set    → !set:op_eq
  (func $op_neq (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $a_str (ref $Str))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Num
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref null any) (ref $Num)
            (local.get $a)))))
      ;; $a is $Num — cast $b and compare
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $num_op_neq
          (local.get $a_num)
          (ref.cast (ref $Num) (local.get $b))))
        (local.get $cont)))

    ;; Try $Str
    (block $not_str
      (local.set $a_str
        (block $is_str (result (ref $Str))
        (br $not_str
          (br_on_cast $is_str (ref null any) (ref $Str)
            (local.get $a)))))
      ;; $a is $Str — cast $b, call str_op_eq, invert
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (i32.eqz (call $str_op_eq
          (local.get $a_str)
          (ref.cast (ref $Str) (local.get $b)))))
        (local.get $cont)))

    ;; Try $Set
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (i32.eqz (call $set_op_eq
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))))
        (local.get $cont)))

    ;; i31ref (booleans, small ints) — !ref.eq identity
    (block $not_i31
      (drop
        (block $is_i31 (result (ref i31))
          (br $not_i31
            (br_on_cast $is_i31 (ref null any) (ref i31)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (i32.eqz (ref.eq
          (ref.cast (ref i31) (local.get $a))
          (ref.cast (ref i31) (local.get $b)))))
        (local.get $cont)))

    ;; Try $Closure -- delegate to apply.wat which owns closure equality.
    (block $not_clos
      (drop
        (block $is_clos (result (ref $Closure))
          (br $not_clos
            (br_on_cast $is_clos (ref null any) (ref $Closure)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $clos_op_neq
          (ref.cast (ref $Closure) (local.get $a))
          (ref.cast (ref $Closure) (local.get $b))))
        (local.get $cont)))

    ;; Try $Dict — negation of the structural equality kernel.
    (block $not_rec
      (drop
        (block $is_rec (result (ref $Dict))
          (br $not_rec
            (br_on_cast $is_rec (ref null any) (ref $Dict)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (i32.eqz (call $_rec_eq (local.get $a) (local.get $b))))
        (local.get $cont)))

    ;; Try $List — negation of the structural equality kernel.
    (block $not_list
      (drop
        (block $is_list (result (ref $List))
          (br $not_list
            (br_on_cast $is_list (ref null any) (ref $List)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (i32.eqz (call $_list_eq (local.get $a) (local.get $b))))
        (local.get $cont)))

    ;; A range (a $Tuple of a Range flavour) -- negation of the structural
    ;; equality kernel. MUST precede the $Inst arm.
    (if (call $is_range (local.get $a))
      (then (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (i32.eqz (call $_range_eq (local.get $a) (local.get $b))))
        (local.get $cont))))

    ;; Try $Inst — negation of nominal+structural instance eq.
    (block $not_inst
      (drop
        (block $is_inst (result (ref $Inst))
          (br $not_inst
            (br_on_cast $is_inst (ref null any) (ref $Inst)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (i32.eqz
            (if (result i32) (ref.test (ref $Inst) (local.get $b))
              (then (call $inst_eq
                (ref.cast (ref $Inst) (local.get $a))
                (ref.cast (ref $Inst) (local.get $b))))
              (else (i32.const 0)))))
        (local.get $cont)))

    ;; Try $Union — negation of structural set equality. MUST precede $Type.
    (block $not_union
      (drop
        (block $is_union (result (ref $Union))
          (br $not_union
            (br_on_cast $is_union (ref null any) (ref $Union)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (i32.eqz
            (if (result i32) (ref.test (ref $Union) (local.get $b))
              (then (call $union_eq
                (ref.cast (ref $Union) (local.get $a))
                (ref.cast (ref $Union) (local.get $b))))
              (else (i32.const 0)))))
        (local.get $cont)))

    ;; Try $Type — negation of identity equality (see op_eq's $Type arm).
    (block $not_type
      (drop
        (block $is_type (result (ref $Type))
          (br $not_type
            (br_on_cast $is_type (ref null any) (ref $Type)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31
          (i32.eqz
            (if (result i32) (ref.test (ref $Type) (local.get $b))
              (then (ref.eq
                (ref.cast (ref eq) (local.get $a))
                (ref.cast (ref eq) (local.get $b))))
              (else (i32.const 0)))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpNeq registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpNeq) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; Disjoint predicate: true iff a and b have no common elements.
  ;; Partial-order escape hatch — for sets where the standard ordering
  ;; relations don't apply.
  ;;   $Set    → set:op_disjoint
  (func $op_disjoint (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_disjoint
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpDisjoint registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpDisjoint) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  (func $op_lt (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — strict subset
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_lt
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpLt registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpLt) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (call $num_op_lt
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b))))
      (local.get $cont)))

  (func $op_lte (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — subset
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_lte
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpLte registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpLte) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (call $num_op_lte
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b))))
      (local.get $cont)))

  (func $op_gt (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — strict superset
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_gt
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpGt registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpGt) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (call $num_op_gt
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b))))
      (local.get $cont)))

  (func $op_gte (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — superset
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_gte
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpGte registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpGte) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (call $num_op_gte
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b))))
      (local.get $cont)))

  ;; =========================================================================
  ;; Logic / bitwise: polymorphic — $Num → integer bitwise, i31ref → boolean
  ;; =========================================================================

  (func $op_not (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $impl (ref null any))

    ;; Try $Num → delegate to int_op_not
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
          (br $not_num
            (br_on_cast $is_num (ref null any) (ref $Num)
              (local.get $a)))))
      (return_call $apply_1
        (local.get $ctx)
        (call $num_op_not (local.get $a_num))
        (local.get $cont)))

    ;; i31ref boolean not (the built-in bool fast path).
    (if (ref.test (ref i31) (local.get $a))
      (then
        (return_call $apply_1
          (local.get $ctx)
          (ref.i31 (i32.eqz (i31.get_s (ref.cast (ref i31) (local.get $a)))))
          (local.get $cont))))

    ;; Cascade miss (a user type): dispatch through the OpNot registry.
    (local.set $impl (call $lookup_op_impl_unary
      (local.get $ctx) (call $OpNot) (local.get $a)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then
        (return_call $apply_3
          (call $args_prepend (ref.as_non_null (local.get $cont))
            (call $args_prepend (ref.as_non_null (local.get $a)) (call $args_empty)))
          (local.get $ctx)
          (local.get $impl))))

    ;; No impl: fall through to the i31 cast (traps with a type error).
    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (i32.eqz (i31.get_s (ref.cast (ref i31) (local.get $a)))))
      (local.get $cont)))

  (func $op_and (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — intersect
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $set_op_and
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))
        (local.get $cont)))

    ;; Try $Num → delegate to int_op_and
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref null any) (ref $Num)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $num_op_and
          (local.get $a_num)
          (ref.cast (ref $Num) (local.get $b)))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpAnd registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpAnd) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    ;; Fallback: i31ref boolean and
    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (i32.and
        (i31.get_s (ref.cast (ref i31) (local.get $a)))
        (i31.get_s (ref.cast (ref i31) (local.get $b)))))
      (local.get $cont)))

  (func $op_or (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — union
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $set_op_or
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))
        (local.get $cont)))

    ;; Try $Num → delegate to int_op_or
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref null any) (ref $Num)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $num_op_or
          (local.get $a_num)
          (ref.cast (ref $Num) (local.get $b)))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpOr registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpOr) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    ;; Fallback: i31ref boolean or
    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (i32.or
        (i31.get_s (ref.cast (ref i31) (local.get $a)))
        (i31.get_s (ref.cast (ref i31) (local.get $b)))))
      (local.get $cont)))

  (func $op_xor (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $a_num (ref $Num))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; Try $Set — symmetric difference
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $set_op_xor
          (local.get $a_set)
          (ref.cast (ref $Set) (local.get $b)))
        (local.get $cont)))

    ;; Try $Num → delegate to int_op_xor
    (block $not_num
      (local.set $a_num
        (block $is_num (result (ref $Num))
        (br $not_num
          (br_on_cast $is_num (ref null any) (ref $Num)
            (local.get $a)))))
      (return_call $apply_1
      (local.get $ctx)
        (call $num_op_xor
          (local.get $a_num)
          (ref.cast (ref $Num) (local.get $b)))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpXor registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpXor) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    ;; Fallback: i31ref boolean xor
    (return_call $apply_1
      (local.get $ctx)
      (ref.i31 (i32.xor
        (i31.get_s (ref.cast (ref i31) (local.get $a)))
        (i31.get_s (ref.cast (ref i31) (local.get $b)))))
      (local.get $cont)))

  ;; =========================================================================
  ;; Type guards — is_seq_like / is_rec_like
  ;; =========================================================================

  ;; is_seq_like(val, succ, fail): succ(val) if seq-shaped ($Tuple/$List/$Set),
  ;; else fail(). A pure predicate: succeeds with `val` UNCHANGED -- the seq ops
  ;; (seq_pop / op_dot / ...) unwrap a $Tuple to its $List payload as they read,
  ;; so the guard must not strip the type here (else identity/pure-rest binds like
  ;; `[..rest]` would leak a bare $List instead of the $Tuple).
  (func $is_seq_like (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $val (ref null any)) (param $succ (ref null any)) (param $fail (ref null any))

    ;; A $Tuple instance IS seq-like -- succeed with the tuple itself.
    (if (ref.test (ref $Tuple_inst) (local.get $val))
      (then (return_call $apply_1
        (local.get $ctx) (local.get $val) (local.get $succ))))

    ;; $List
    (block $not_list
      (block $is_list (result (ref $List))
        (br $not_list
          (br_on_cast $is_list (ref null any) (ref $List)
            (local.get $val))))
      (drop)
      (return_call $apply_1
      (local.get $ctx) (local.get $val) (local.get $succ)))

    ;; $Set
    (block $not_set
      (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $val))))
      (drop)
      (return_call $apply_1
      (local.get $ctx) (local.get $val) (local.get $succ)))

    (return_call $apply_0
      (local.get $ctx) (local.get $fail)))

  ;; is_rec_like(val, succ, fail): succ(payload) if $Dict or a $Rec instance,
  ;; else fail(). A pure predicate: a $Rec instance succeeds with the RECORD
  ;; itself unchanged -- the dict ops (rec_pop / op_dot / ...) unwrap to the
  ;; $Dict payload as they read (via as_impl), so the guard must not strip the
  ;; type here (else `{..rest}` would leak a bare $Dict instead of the $Rec).
  ;; Plain $Dict succeeds with itself; an $Enum unwraps to its case namespace.
  (func $is_rec_like (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $val (ref null any)) (param $succ (ref null any)) (param $fail (ref null any))
    (if (ref.test (ref $Rec_inst) (local.get $val))
      (then (return_call $apply_1
        (local.get $ctx) (local.get $val) (local.get $succ))))
    ;; An $Enum is rec-like over its cases: `{Some, None} = Opt` destructures the
    ;; case namespace. Unwrap to the $cases dict (name -> case-type) and succeed
    ;; with THAT, so rec_pop reads case types by name.
    (if (ref.test (ref $Enum) (local.get $val))
      (then (return_call $apply_1
        (local.get $ctx) (call $enum_cases (local.get $val)) (local.get $succ))))
    (block $not_rec
      (block $is_rec (result (ref $Dict))
        (br $not_rec
          (br_on_cast $is_rec (ref null any) (ref $Dict)
            (call $rec_payload (local.get $val)))))
      (drop)
      (return_call $apply_1
      (local.get $ctx) (local.get $val) (local.get $succ)))
    (return_call $apply_0
      (local.get $ctx) (local.get $fail)))

  ;; guard_apply(ctx, guard, val, succ, fail): unified pattern guard. Br-casts
  ;; the guard to decide membership, then branches to succ(val) or fail():
  ;;   - rec/tuple PROTOCOL singletons -> structural test via is_rec_like /
  ;;     is_seq_like. The singletons are interim magic i31 sentinels (0 = rec,
  ;;     1 = tuple) emitted by lowering for bare `{...}`/`[...]` patterns.
  ;;     TODO(guard-protocol-values): replace the i31 sentinels with real
  ;;     protocol type values once intrinsics/FQN-globals are unified.
  ;;   - a $Type    -> nominal instance test (is_instance, $base-chain walk).
  ;;   - a $Closure -> fink predicate fn: apply guard(val) with a branch cont;
  ;;     the predicate calls the cont with a bool that resumes succ/fail.
  (func $guard_apply (@pub)
    (param $ctx (ref null any))
    (param $guard (ref null any)) (param $val (ref null any))
    (param $succ (ref null any)) (param $fail (ref null any))
    ;; Protocol singletons: i31 sentinel (0 = rec-like, 1 = tuple-like). A bare
    ;; `{...}`/`[...]` pattern names no type, so it PROJECTS the value to its
    ;; anonymous base type (rec/tuple) on success -- the guard-level analogue of
    ;; a named `Foo _` projecting to `Foo`. is_rec_like/is_seq_like stay pure
    ;; predicates (membership only); the base projection lives here, so a bound
    ;; rest (`{..r}`/`[..r]`) or the whole destructured value decays to base.
    (if (ref.test (ref i31) (local.get $guard))
      (then
        (if (i32.eqz (i31.get_s (ref.cast (ref i31) (local.get $guard))))
          (then (return_call $is_rec_like
            (local.get $ctx) (call $project_base_rec (local.get $val))
            (local.get $succ) (local.get $fail))))
        (return_call $is_seq_like
          (local.get $ctx) (call $project_base_tuple (local.get $val))
          (local.get $succ) (local.get $fail))))
    ;; Union guard: membership test against the member set. A union classifies
    ;; -- it has no fields of its own to project to -- so on match succ with
    ;; `val` UNCHANGED (the value keeps its concrete member type, so a further
    ;; match can discriminate). MUST precede the $Type arm: $Union <: $Type, and
    ;; the $Type arm's is_instance/project would misread a union.
    (if (ref.test (ref $Union) (local.get $guard))
      (then
        (if (call $is_union_member (local.get $val) (local.get $guard))
          ;; A union classifies -- no fields to peel. Wrap success as `[val]` so a
          ;; single-ident bind (`FooOrSpam x`) seq-pops the whole value. The value
          ;; keeps its concrete member type inside the seq.
          (then (return_call $apply_1
            (local.get $ctx)
            (call $list_prepend (ref.as_non_null (local.get $val)) (call $list_empty))
            (local.get $succ))))
        (return_call $apply_0 (local.get $ctx) (local.get $fail))))
    ;; Enum-level guard: like a union, an enum classifies its cases -- no fields
    ;; of its own to peel. Wrap success as `[val]` so a single-ident bind
    ;; (`Opt o`) seq-pops the whole case instance. MUST precede the $Type arm
    ;; ($Enum <: $Type). is_instance walks the case's $base chain to the enum.
    (if (ref.test (ref $Enum) (local.get $guard))
      (then
        (if (call $is_instance (local.get $val) (local.get $guard))
          (then (return_call $apply_1
            (local.get $ctx)
            (call $list_prepend (ref.as_non_null (local.get $val)) (call $list_empty))
            (local.get $succ))))
        (return_call $apply_0 (local.get $ctx) (local.get $fail))))
    ;; Fn-type guard: a fn-type instance ($FnInst) is a tagged callable, not a
    ;; field-bearing value -- nothing to peel. Wrap success as `[val]` so a
    ;; single-ident bind (`Foo f`) seq-pops the whole instance. MUST precede the
    ;; $Type arm ($FnType <: $Type).
    (if (ref.test (ref $FnType) (local.get $guard))
      (then
        (if (call $is_instance (local.get $val) (local.get $guard))
          (then (return_call $apply_1
            (local.get $ctx)
            (call $list_prepend (ref.as_non_null (local.get $val)) (call $list_empty))
            (local.get $succ))))
        (return_call $apply_0 (local.get $ctx) (local.get $fail))))
    ;; Nominal type guard: is_instance ($base-walk). On match, DOWNCAST val to
    ;; the guard type (project to its fields) and succ with the projection;
    ;; else fail().
    (if (ref.test (ref $Type) (local.get $guard))
      (then (return_call $_type_guard_project
        (local.get $ctx) (local.get $guard) (local.get $val)
        (local.get $succ) (local.get $fail))))
    ;; Predicate guard: apply guard(val) with a branch cont (conts-first).
    (return_call $apply_2_vals
      (local.get $ctx)
      (call $make_guard_branch
        (local.get $ctx)
        (ref.as_non_null (local.get $succ)) (ref.as_non_null (local.get $fail))
        (local.get $val))
      (local.get $val)
      (local.get $guard)))

  ;; -- typed-destructure guard variants --------------------------------
  ;;
  ;; A typed pattern's guard is chosen at lowering by the pattern's FORM, exactly
  ;; mirroring construction (apply_tagged_rec / apply_tagged_tpl / type_apply):
  ;;
  ;;   guard_apply     `Foo _` / `Foo foo`  -- guard-only / whole-bind (any type)
  ;;   guard_apply_rec `Foo{bar}` (adjacent) -- rec destructure (rec type only)
  ;;   guard_apply_tpl `Foo[bar]` (adjacent) -- tuple destructure (tuple only)
  ;;   guard_apply_pos `Foo a, b`            -- positional peel (tuple/generic;
  ;;                                            a concrete rec type is an error)
  ;;
  ;; A form/flavour mismatch traps ($panic + PanicReason wire code). On a match
  ;; all four share `$_type_guard_project` -- is_instance + project the instance
  ;; to its fields (rec feeds its `{..}` matcher; tuple positionally peels).

  ;; $_type_guard_project(ctx, guard, val, succ, fail) -- the shared nominal
  ;; project: is_instance($base-walk) then downcast/project to fields on match.
  (func $_type_guard_project (@pub)
    (param $ctx (ref null any))
    (param $guard (ref null any)) (param $val (ref null any))
    (param $succ (ref null any)) (param $fail (ref null any))
    (if (call $is_instance (local.get $val) (local.get $guard))
      (then
        ;; A field-bearing / seq-like value is passed as-is: an $Inst (rec/tuple)
        ;; is projected (tuple is seq-like -> positional peels; rec feeds its
        ;; `{...}` matcher); a $Set is already seq-like. An INTRINSIC scalar
        ;; (int/str/float: native, no fields) is wrapped `[val]` so a single-ident
        ;; whole-bind seq-pops it.
        (if (i32.or
              (ref.test (ref $Inst) (local.get $val))
              (ref.test (ref $Set) (local.get $val)))
          (then (return_call $apply_1
            (local.get $ctx)
            (call $project_inst (local.get $val) (local.get $guard))
            (local.get $succ)))
          (else (return_call $apply_1
            (local.get $ctx)
            (call $list_prepend (ref.as_non_null (local.get $val)) (call $list_empty))
            (local.get $succ))))))
    (return_call $apply_0 (local.get $ctx) (local.get $fail)))

  ;; `Foo{bar}` -- tagged rec destructure. The head must be a rec type, OR a
  ;; GENERIC (whose flavour is only known once applied -- allow it through; a
  ;; concrete instance guarded against a generic rec still projects by fields).
  ;; (Same (ctx, guard, val, succ, fail) shape as guard_apply.)
  (func $guard_apply_rec (@pub)
    (param $ctx (ref null any))
    (param $guard (ref null any)) (param $val (ref null any))
    (param $succ (ref null any)) (param $fail (ref null any))
    (if (i32.eqz (ref.test (ref $Type) (local.get $guard)))
      (then (call $panic (i32.const 5))))         ;; TaggedOnNonType
    (if (i32.and
          (i32.eqz (ref.test (ref $RecType) (local.get $guard)))
          (i32.eqz (call $is_generic_type (local.get $guard))))
      (then (call $panic (i32.const 3))))         ;; NotARecType
    (return_call $_type_guard_project
      (local.get $ctx) (local.get $guard) (local.get $val)
      (local.get $succ) (local.get $fail)))

  ;; `Foo[bar]` -- tagged tuple destructure. The head must be a tuple type, OR a
  ;; GENERIC (flavour known only once applied).
  (func $guard_apply_tpl (@pub)
    (param $ctx (ref null any))
    (param $guard (ref null any)) (param $val (ref null any))
    (param $succ (ref null any)) (param $fail (ref null any))
    (if (i32.eqz (ref.test (ref $Type) (local.get $guard)))
      (then (call $panic (i32.const 5))))         ;; TaggedOnNonType
    (if (i32.and
          (i32.eqz (ref.test (ref $TupleType) (local.get $guard)))
          (i32.eqz (call $is_generic_type (local.get $guard))))
      (then (call $panic (i32.const 4))))         ;; NotATupleType
    (return_call $_type_guard_project
      (local.get $ctx) (local.get $guard) (local.get $val)
      (local.get $succ) (local.get $fail)))

  ;; `Foo a, b` -- positional peel. The lowering positional path is SHARED by
  ;; typed destructures AND predicate guards (`is_even y`), so this only adds the
  ;; rec-positional check, then defers to the full guard_apply (which handles
  ;; predicates, unions, enums, and the nominal project). A CONCRETE rec type has
  ;; no positional form (it destructures only via tagged `Foo{..}`), so peeling
  ;; one positionally is a user error; a generic rec type is fine (params).
  (func $guard_apply_pos (@pub)
    (param $ctx (ref null any))
    (param $guard (ref null any)) (param $val (ref null any))
    (param $succ (ref null any)) (param $fail (ref null any))
    (if (ref.test (ref $RecType) (local.get $guard))
      (then
        (if (i32.eqz (call $is_generic_type (local.get $guard)))
          (then (call $panic (i32.const 2))))))   ;; RecTypePositional
    (return_call $guard_apply
      (local.get $ctx) (local.get $guard) (local.get $val)
      (local.get $succ) (local.get $fail)))

  ;; =========================================================================
  ;; Collection predicates (polymorphic — dispatch on type tag)
  ;; =========================================================================

  ;; Polymorphic empty: dispatch on value type to module predicates.
  ;;   null     → true (always empty)
  ;;   $List    → list_op_empty
  ;;   $Dict     → rec_op_empty
  (func $op_empty (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $val (ref null any)) (param $cont (ref null any))
    (local $a_set (ref $Set))
    (local $impl (ref null any))

    ;; null = empty
    (if (ref.is_null (local.get $val))
      (then
        (return_call $apply_1
      (local.get $ctx)
          (ref.i31 (i32.const 1))
          (local.get $cont))))

    ;; $Tuple / $List → list_op_empty. A `[...]` is a $Tuple wrapping a $List;
    ;; unwrap via tup_payload so the cast matches, and hand list_op_empty the
    ;; bare payload (it walks cons cells).
    (block $not_list
      (block $is_list (result (ref $List))
        (br $not_list
          (br_on_cast $is_list (ref null any) (ref $List)
            (call $tup_payload (local.get $val)))))
      (drop)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $list_op_empty (call $tup_payload (local.get $val))))
        (local.get $cont)))

    ;; $Dict → rec_op_empty
    (block $not_rec
      (block $is_rec (result (ref $Dict))
        (br $not_rec
          (br_on_cast $is_rec (ref null any) (ref $Dict)
            (call $rec_payload (local.get $val)))))
      (drop)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $dict_op_empty (local.get $val)))
        (local.get $cont)))

    ;; $Set → set:op_empty
    (block $not_set
      (local.set $a_set
        (block $is_set (result (ref $Set))
          (br $not_set
            (br_on_cast $is_set (ref null any) (ref $Set)
              (local.get $val)))))
      (return_call $apply_1
        (local.get $ctx)
        (ref.i31 (call $set_op_empty (local.get $a_set)))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpEmpty registry.
    (local.set $impl (call $lookup_op_impl_unary
      (local.get $ctx) (call $OpEmpty) (local.get $val)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_un_impl
        (local.get $ctx) (local.get $val)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; =========================================================================
  ;; Sequence destructure: `[head, ..tail]` patterns
  ;; =========================================================================

  ;; seq_pop(cursor, fail, succ): peel one element off any seq-like
  ;; container.
  ;;   $List → list:seq_pop
  ;;   $Set  → set:seq_pop
  ;; If empty: tail-call fail() with no args.
  ;; Else: tail-call succ(head, tail) with two args.
  (func $seq_pop (@pub)
      (param $ctx (ref null any))
    (param $cursor (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))

    ;; $Set → set:seq_pop
    (block $not_set
      (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $cursor))))
      (drop)
      (return_call $set_seq_pop
        (local.get $ctx)
        (local.get $cursor) (local.get $fail) (local.get $succ)))

    ;; Default: list (or $Nil)
    (return_call $list_seq_pop
      (local.get $ctx)
      (local.get $cursor) (local.get $fail) (local.get $succ)))

  ;; seq_prepend(val, seq, cont): cons-style prepend for any seq-like
  ;; container. Today $List only — sets and other seq types could
  ;; gain a typed impl in future.
  (func $seq_prepend (@pub)
      (param $ctx (ref null any))
    (param $val (ref null any)) (param $seq (ref null any)) (param $cont (ref null any))
    (return_call $list_seq_prepend
      (local.get $ctx)
      (local.get $val) (local.get $seq) (local.get $cont)))

  ;; seq_concat(a, b, cont): concatenate two seqs. Today $List only;
  ;; other seq types could gain a typed impl in future. Used for list
  ;; literals containing a spread (`[..xs, y]`, `[..a, ..b]`).
  (func $seq_concat (@pub)
      (param $ctx (ref null any))
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (return_call $list_seq_concat
      (local.get $ctx)
      (local.get $a) (local.get $b) (local.get $cont)))

  ;; seq_pop_back(cursor, fail, succ): peel one element off the END of a
  ;; seq-like container. Currently only $List is supported (sets have no
  ;; defined ordering, so "last" isn't meaningful).
  ;; If empty: tail-call fail() with no args.
  ;; Else: tail-call succ(init, last) with two args.
  (func $seq_pop_back (@pub)
      (param $ctx (ref null any))
    (param $cursor (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))

    (return_call $list_seq_pop_back
      (local.get $ctx)
      (local.get $cursor) (local.get $fail) (local.get $succ)))

  ;; =========================================================================
  ;; Membership: `in` / `not in` — dispatch on container type
  ;; =========================================================================

  ;; op_in(val, container, cont) → bool
  (func $op_in (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $range (ref any))
    (local $rec (ref $Dict))
    (local $set (ref $Set))
    (local $impl (ref null any))

    ;; Range membership (b is a $Tuple of a Range flavour).
    (block $not_range
      (br_if $not_range (i32.eqz (call $is_range (local.get $b))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $range_op_in
          (ref.cast (ref $I64) (local.get $a))
          (ref.as_non_null (local.get $b))))
        (local.get $cont)))

    ;; Try $Dict
    (block $not_rec
      (block $is_rec (result (ref $Dict))
        (br $not_rec
          (br_on_cast $is_rec (ref null any) (ref $Dict)
            (call $rec_payload (local.get $b)))))
      (local.set $rec)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $dict_op_in
          (local.get $rec)
          (ref.cast (ref eq) (local.get $a))))
        (local.get $cont)))

    ;; Try $Set
    (block $not_set
      (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $b))))
      (local.set $set)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_in
          (local.get $set)
          (ref.cast (ref eq) (local.get $a))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpIn registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpIn) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; op_notin(val, container, cont) → bool
  (func $op_notin (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $range (ref any))
    (local $rec (ref $Dict))
    (local $set (ref $Set))
    (local $impl (ref null any))

    ;; Range non-membership (b is a $Tuple of a Range flavour).
    (block $not_range
      (br_if $not_range (i32.eqz (call $is_range (local.get $b))))
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $range_op_not_in
          (ref.cast (ref $I64) (local.get $a))
          (ref.as_non_null (local.get $b))))
        (local.get $cont)))

    ;; Try $Dict
    (block $not_rec
      (block $is_rec (result (ref $Dict))
        (br $not_rec
          (br_on_cast $is_rec (ref null any) (ref $Dict)
            (call $rec_payload (local.get $b)))))
      (local.set $rec)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $dict_op_notin
          (local.get $rec)
          (ref.cast (ref eq) (local.get $a))))
        (local.get $cont)))

    ;; Try $Set
    (block $not_set
      (block $is_set (result (ref $Set))
        (br $not_set
          (br_on_cast $is_set (ref null any) (ref $Set)
            (local.get $b))))
      (local.set $set)
      (return_call $apply_1
      (local.get $ctx)
        (ref.i31 (call $set_op_notin
          (local.get $set)
          (ref.cast (ref eq) (local.get $a))))
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpNotIn registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpNotIn) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; =========================================================================
  ;; Member access: `.` — dispatch on container type
  ;; =========================================================================

  ;; op_dot(container, key, cont) → val
  ;;   $Str  → str_op_dot
  ;;   $Dict  → rec_op_dot
  ;;   $List → list_op_dot
  (func $op_dot (@pub)
      (param $ctx (ref null any))
    (param $container (ref null any)) (param $key (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))

    ;; Try $Enum — member access is case lookup: `Opt.Some` reads the `Some`
    ;; case type out of the enum's $cases dict. Delegate to dict op_dot on the
    ;; cases dict (the case type then constructs/guards like any $Type).
    (if (ref.test (ref $Enum) (local.get $container))
      (then
        (return_call $dict_op_dot
          (local.get $ctx)
          (call $enum_cases (local.get $container))
          (local.get $key)
          (local.get $cont))))

    ;; Try $Inst (typed instance) — unwrap to the bare payload and re-dispatch.
    ;; Reads strip the type; the bare-collection arm below does the work.
    (if (ref.test (ref $Inst) (local.get $container))
      (then
        (return_call $op_dot
          (local.get $ctx)
          (call $inst_payload (local.get $container))
          (local.get $key)
          (local.get $cont))))

    ;; Try $Str
    (block $not_str
      (block $is_str (result (ref $Str))
        (br $not_str
          (br_on_cast $is_str (ref null any) (ref $Str)
            (local.get $container))))
      (drop)
      (return_call $str_op_dot
        (local.get $ctx)
        (local.get $container)
        (local.get $key)
        (local.get $cont)))

    ;; Try $Dict
    (block $not_rec
      (block $is_rec (result (ref $Dict))
        (br $not_rec
          (br_on_cast $is_rec (ref null any) (ref $Dict)
            (call $rec_payload (local.get $container)))))
      (drop)
      (return_call $dict_op_dot
        (local.get $ctx)
        (local.get $container)
        (local.get $key)
        (local.get $cont)))

    ;; Try $List
    (block $not_list
      (block $is_list (result (ref $List))
        (br $not_list
          (br_on_cast $is_list (ref null any) (ref $List)
            (local.get $container))))
      (drop)
      (return_call $list_op_dot
        (local.get $ctx)
        (local.get $container)
        (local.get $key)
        (local.get $cont)))

    ;; Cascade miss (a user type): dispatch through the OpDot registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpDot) (local.get $container) (local.get $key)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $container) (local.get $key)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    (unreachable))

  ;; =========================================================================
  ;; Shift left: `<<` — numeric bitwise shift
  ;; =========================================================================

  (func $op_shl (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))

    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_shl
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))

  ;; =========================================================================
  ;; Shift right: `>>` — numeric bitwise shift
  ;; =========================================================================

  (func $op_shr (@pub)
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (local $impl (ref null any))

    ;; Cascade miss (a user type): dispatch through the OpShr registry.
    (local.set $impl (call $lookup_op_impl
      (local.get $ctx) (call $OpShr) (local.get $a) (local.get $b)))
    (if (i32.eqz (ref.is_null (local.get $impl)))
      (then (return_call $apply_bin_impl
        (local.get $ctx) (local.get $a) (local.get $b)
        (local.get $cont) (ref.as_non_null (local.get $impl)))))

    ;; Fallback: numeric shift right
    (return_call $apply_1
      (local.get $ctx)
      (call $num_op_shr
        (ref.cast (ref $Num) (local.get $a))
        (ref.cast (ref $Num) (local.get $b)))
      (local.get $cont)))


  ;; =========================================================================
  ;; Protocol registry — register / resolve
  ;; =========================================================================
  ;;
  ;; A stop-gap runtime resolver for ad-hoc polymorphism. An impl is keyed by
  ;; the triple (protocol, arg-type-1, arg-type-2), packed into one i64:
  ;;
  ;;     key = (proto_id << 48) | (t1 << 24) | t2      ;; 16 / 24 / 24 bits
  ;;
  ;; The fields are dense arena type-ids. Widths are UNGUARDED: ids are
  ;; assumed < 2^24 (types) / 2^16 (protocols); no program comes close, and
  ;; this whole path is meant to be erased by inference once statically-known
  ;; call sites monomorphize to direct calls. If the id space is ever stressed
  ;; a truncated id would alias two types onto one key -- add a range check in
  ;; register_type then.
  ;;
  ;; The registry is a plain rec ({} from fink); register returns an updated
  ;; rec, resolve looks the impl up. Both are $Fn3 closures fink imports.
  ;;
  ;; Param-type order: fn-type $params are reverse-stored, so idx 0 is the
  ;; LAST declared param (t2) and idx 1 is the first (t1). resolve keys the
  ;; first value's type as t1 and the second as t2, matching.

  ;; pack(proto_id, t1, t2, t3) -> boxed i64 key. Four 16-bit fields:
  ;; proto | t1 | t2 | t3. Unused arg slots pass 0 (the reserved "no type"
  ;; sentinel), so unary keys as (proto, t1, 0, 0), binary as
  ;; (proto, t1, t2, 0), ternary fills all three -- arity self-describing by
  ;; trailing zeros. Ids/protos are assumed < 2^16 (unguarded; no program
  ;; comes close, and this path is erased by inference at monomorphic sites).
  ;; type_id_at(list, idx) -> arena id of the idx-th element, or 0 if the
  ;; list has fewer than idx+1 elements. Lets register pack a 1/2/3-element
  ;; arg-types list into the fixed 3-slot key, zero-filling missing slots.
  (func $type_id_at (param $list (ref null any)) (param $idx i32) (result i32)
    (local $lst (ref $List))
    (local $i i32)
    (local.set $lst (ref.cast (ref $List) (local.get $list)))
    (local.set $i (local.get $idx))
    (block $done
      (loop $walk
        (br_if $done (i32.eqz (local.get $i)))
        (if (call $list_is_empty (local.get $lst))
          (then (return (i32.const 0))))
        (local.set $lst (call $list_tail (local.get $lst)))
        (local.set $i (i32.sub (local.get $i) (i32.const 1)))
        (br $walk)))
    (if (call $list_is_empty (local.get $lst))
      (then (return (i32.const 0))))
    (return (call $type_arena_id (call $list_head (local.get $lst)))))

  ;; args_type_id_at(args, idx) -> runtime type-id of the idx-th arg value in
  ;; a CPS args list, or 0 if the list is shorter. Lets resolve key on any
  ;; 1-3 args (the arity-agnostic `protocol` dispatcher spreads its args in).
  (func $args_type_id_at (param $args (ref null any)) (param $idx i32) (result i32)
    (local $lst (ref $List))
    (local $i i32)
    (local.set $lst (ref.cast (ref $List) (local.get $args)))
    (local.set $i (local.get $idx))
    (block $done
      (loop $walk
        (br_if $done (i32.eqz (local.get $i)))
        (if (call $list_is_empty (local.get $lst))
          (then (return (i32.const 0))))
        (local.set $lst (call $list_tail (local.get $lst)))
        (local.set $i (i32.sub (local.get $i) (i32.const 1)))
        (br $walk)))
    (if (call $list_is_empty (local.get $lst))
      (then (return (i32.const 0))))
    (return (call $type_id_of (call $list_head (local.get $lst)))))

  (func $proto_key
    (param $proto i32) (param $t1 i32) (param $t2 i32) (param $t3 i32)
    (result (ref $I64))
    (call $box_i64
      (i64.or
        (i64.or
          (i64.shl (i64.extend_i32_u (local.get $proto)) (i64.const 48))
          (i64.shl (i64.extend_i32_u (local.get $t1))    (i64.const 32)))
        (i64.or
          (i64.shl (i64.extend_i32_u (local.get $t2))    (i64.const 16))
          (i64.extend_i32_u (local.get $t3))))))

  ;; proto_id(x) -> the dense arena id keying the registry. A protocol is always
  ;; named by its dispatcher -- a $FnInst tagged with the protocol type's id
  ;; ($proto_dispatcher). register (via impl), resolve (inside the dispatcher),
  ;; and lookup_op_key (the operator cascade-miss, reading the stored dispatcher)
  ;; all pass the dispatcher, so its tagged type-id is the key.
  (func $proto_id (param $x (ref null any)) (result i32)
    (call $type_id_of (local.get $x)))

  ;; register(reg, proto, arg_types, impl) -> reg'
  ;; CPS args = [cont, reg, proto, arg_types, impl]. `arg_types` is a fink
  ;; list of the dispatch types, in declared order ([T1, T2]); their arena
  ;; ids form the key. STOP-GAP: the types are handed in explicitly because
  ;; there is no HM inference yet to recover them from a plain impl fn. When
  ;; inference lands, `arg_types` drops and the impl fn's inferred type keys
  ;; it (impl becomes a compiler construct that unifies the fn's principal
  ;; type against the protocol generic).
  (elem declare func $register_apply)
  (func $register_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $reg (ref null any))
    (local $proto (ref null any))
    (local $arg_types (ref $List))
    (local $impl (ref null any))

    (local.set $cont      (call $args_head (local.get $args)))
    (local.set $args      (call $args_tail (local.get $args)))
    (local.set $reg       (call $args_head (local.get $args)))
    (local.set $args      (call $args_tail (local.get $args)))
    (local.set $proto     (call $args_head (local.get $args)))
    (local.set $args      (call $args_tail (local.get $args)))
    ;; `[type, ...]` is a $Tuple (new type system) wrapping a $List -- unwrap to
    ;; the bare $List the type_id_at walker reads.
    (local.set $arg_types (ref.cast (ref $List) (call $tup_payload (call $args_head (local.get $args)))))
    (local.set $args      (call $args_tail (local.get $args)))
    (local.set $impl      (call $args_head (local.get $args)))

    (return_call $apply_1
      (local.get $ctx)
      (call $rec_set_any
        (local.get $reg)
        (call $proto_key
          (call $proto_id (local.get $proto))
          (call $type_id_at (local.get $arg_types) (i32.const 0))
          (call $type_id_at (local.get $arg_types) (i32.const 1))
          (call $type_id_at (local.get $arg_types) (i32.const 2)))
        (ref.cast (ref eq) (local.get $impl)))
      (local.get $cont)))

  (global $register_closure (ref $Closure)
    (struct.new $Closure (ref.func $register_apply) (ref.null $Captures)))

  (func $register (@pub) (result (ref any))
    (global.get $register_closure))

  ;; resolve(reg, proto, ..args) -> impl
  ;; CPS args = [cont, reg, proto, arg0, arg1, ...]. After cont/reg/proto,
  ;; the remaining list is the dispatch args (1-3), spread in by the
  ;; arity-agnostic `protocol` dispatcher. Keys on their runtime types,
  ;; zero-filling unused slots.
  (elem declare func $resolve_apply)
  (func $resolve_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $reg (ref null any))
    (local $proto (ref null any))

    (local.set $cont  (call $args_head (local.get $args)))
    (local.set $args  (call $args_tail (local.get $args)))
    (local.set $reg   (call $args_head (local.get $args)))
    (local.set $args  (call $args_tail (local.get $args)))
    (local.set $proto (call $args_head (local.get $args)))
    (local.set $args  (call $args_tail (local.get $args)))

    (return_call $apply_1
      (local.get $ctx)
      (call $dict_get
        (local.get $reg)
        (call $proto_key
          (call $proto_id (local.get $proto))
          (call $args_type_id_at (local.get $args) (i32.const 0))
          (call $args_type_id_at (local.get $args) (i32.const 1))
          (call $args_type_id_at (local.get $args) (i32.const 2))))
      (local.get $cont)))

  (global $resolve_closure (ref $Closure)
    (struct.new $Closure (ref.func $resolve_apply) (ref.null $Captures)))

  (func $resolve (@pub) (result (ref any))
    (global.get $resolve_closure))


  ;; proto_dispatcher(proto, f) -> $FnInst -- tag the dispatcher closure `f`
  ;; with the protocol type `proto`, making `protocol P`'s result a genuine
  ;; typed function (a `P` guard recognizes it) rather than a bare closure.
  ;; CPS args = [cont, proto, f]. Arity/shape are not enforced yet: resolve
  ;; keys on runtime arg types, impl passes types explicitly, so tagging by
  ;; type-id alone is all the current model needs.
  (elem declare func $proto_dispatcher_apply)
  (func $proto_dispatcher_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $proto (ref null any))
    (local $f (ref null any))

    (local.set $cont  (call $args_head (local.get $args)))
    (local.set $args  (call $args_tail (local.get $args)))
    (local.set $proto (call $args_head (local.get $args)))
    (local.set $args  (call $args_tail (local.get $args)))
    (local.set $f     (call $args_head (local.get $args)))

    (return_call $apply_1
      (local.get $ctx)
      (call $tag_fn (local.get $proto) (local.get $f))
      (local.get $cont)))

  (global $proto_dispatcher_closure (ref $Closure)
    (struct.new $Closure (ref.func $proto_dispatcher_apply) (ref.null $Captures)))

  (func $proto_dispatcher (@pub) (result (ref any))
    (global.get $proto_dispatcher_closure))


  ;; =========================================================================
  ;; Operator cascade-miss dispatch
  ;; =========================================================================
  ;;
  ;; When an op_* cascade reaches a type it doesn't hardcode (a user type),
  ;; it consults the protocol registry. The registry lives at a ctx slot
  ;; keyed by a fink-minted `unique _`; std/protocols.fnk hands that key to
  ;; `set_protocols_key` at init so this wat code can name the slot. The
  ;; operator PROTOCOL TYPE (OpPlus/...) comes from rt/operators.wat globals,
  ;; set by std/operators.fnk. Both are only READ on a miss (user type),
  ;; which can't happen before those fink modules loaded -- but we null-guard
  ;; defensively and fall through to the original trap if unset.

  ;; The protocol-registry ctx-slot key (a fink-minted unique id), stashed by
  ;; std/protocols.fnk via set_protocols_key.
  (global $protocols_key (mut (ref null any)) (ref.null none))

  (elem declare func $set_protocols_key_apply)
  (func $set_protocols_key_apply (type $Fn3)
    (param $_caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (local $cont (ref null any))
    (local $key (ref null any))
    (local.set $cont (call $args_head (local.get $args)))
    (local.set $args (call $args_tail (local.get $args)))
    (local.set $key  (call $args_head (local.get $args)))
    (global.set $protocols_key (local.get $key))
    (return_call $apply_1 (local.get $ctx) (local.get $key) (local.get $cont)))

  (global $set_protocols_key_closure (ref $Closure)
    (struct.new $Closure (ref.func $set_protocols_key_apply) (ref.null $Captures)))

  (func $set_protocols_key (@pub) (result (ref any))
    (global.get $set_protocols_key_closure))

  ;; lookup_op_key(ctx, proto, t1, t2, t3) -> the impl closure or null.
  ;; Core of the cascade-miss lookup: reads the registry from the ctx slot
  ;; and probes it with the packed (proto, t1, t2, t3) key. Callers supply
  ;; the arg type-ids (0 for unused slots), so the same lookup serves unary,
  ;; binary and ternary operators.
  (func $lookup_op_key
    (param $ctx (ref null any)) (param $proto (ref null any))
    (param $t1 i32) (param $t2 i32) (param $t3 i32)
    (result (ref null any))
    (local $reg (ref null any))
    (if (ref.is_null (global.get $protocols_key)) (then (return (ref.null any))))
    (if (ref.is_null (local.get $proto)) (then (return (ref.null any))))
    (local.set $reg
      (call $dict_get_any
        (call $ctx_user (local.get $ctx))
        (global.get $protocols_key)))
    (if (ref.is_null (local.get $reg)) (then (return (ref.null any))))
    (return
      (call $dict_get
        (local.get $reg)
        (call $proto_key
          (call $proto_id (local.get $proto))
          (local.get $t1) (local.get $t2) (local.get $t3)))))

  ;; lookup_op_impl(ctx, proto, a, b) -> impl or null. Binary miss-path.
  (func $lookup_op_impl
    (param $ctx (ref null any)) (param $proto (ref null any))
    (param $a (ref null any)) (param $b (ref null any))
    (result (ref null any))
    (return_call $lookup_op_key
      (local.get $ctx) (local.get $proto)
      (call $type_id_of (local.get $a))
      (call $type_id_of (local.get $b))
      (i32.const 0)))

  ;; lookup_op_impl_unary(ctx, proto, a) -> impl or null. Unary miss-path.
  (func $lookup_op_impl_unary
    (param $ctx (ref null any)) (param $proto (ref null any))
    (param $a (ref null any))
    (result (ref null any))
    (return_call $lookup_op_key
      (local.get $ctx) (local.get $proto)
      (call $type_id_of (local.get $a))
      (i32.const 0) (i32.const 0)))

  ;; apply_bin_impl(ctx, a, b, cont, impl): tail-apply a resolved binary
  ;; operator impl to (a, b) with our own cont. apply_3's args list is
  ;; [cont, a, b] (cont heads the list, real args follow).
  (func $apply_bin_impl
    (param $ctx (ref null any))
    (param $a (ref null any)) (param $b (ref null any))
    (param $cont (ref null any)) (param $impl (ref null any))
    (return_call $apply_3
      (call $args_prepend (ref.as_non_null (local.get $cont))
        (call $args_prepend (ref.as_non_null (local.get $a))
          (call $args_prepend (ref.as_non_null (local.get $b)) (call $args_empty))))
      (local.get $ctx)
      (local.get $impl)))

  ;; apply_un_impl(ctx, a, cont, impl): tail-apply a resolved unary operator
  ;; impl to (a) with our own cont. args list is [cont, a].
  (func $apply_un_impl
    (param $ctx (ref null any)) (param $a (ref null any))
    (param $cont (ref null any)) (param $impl (ref null any))
    (return_call $apply_3
      (call $args_prepend (ref.as_non_null (local.get $cont))
        (call $args_prepend (ref.as_non_null (local.get $a)) (call $args_empty)))
      (local.get $ctx)
      (local.get $impl)))


)
