;; Range — immutable numeric range
;;
;; A range is a first-class instance (new type system): the $Range struct (a
;; $Inst subtype defined in types.wat) holds start + nullable end as $I64.
;; Exclusivity is the NOMINAL TYPE, not a stored flag -- three flavour types
;; derive from a base `Range`:
;;   RangeExcl  `start..end`   -- exclusive upper bound
;;   RangeIncl  `start...end`  -- inclusive upper bound
;;   RangeFrom  `start..`      -- open (null end)
;; All exported to userland (std/range.fnk) so protocols can be impl'd per
;; flavour. Membership: start <= val and (val < end | val <= end | open).
;; Bounds are $I64; non-int operands trap at the cast. Step field: TODO.

(module

  ;; Type imports
  (import "rt/int.wat"  "Int"  (type $Int  (sub any) (struct)))
  (import "rt/int.wat"  "I64"  (type $I64  (sub $Int (struct (field $ival i64)))))
  (import "rt/str.wat"  "Str"  (type $Str  (sub any) (struct)))
  (import "rt/str.wat"  "ByteArray" (type $ByteArray (array (mut i8))))
  ;; A range is a first-class instance (new type system): $Range (defined in
  ;; types.wat so its $Inst supertype precedes it in the type section) carries a
  ;; $type_id, so get_type / is_instance / dispatch resolve ranges through the
  ;; uniform $Inst path. types.wat owns the struct surface (new_range / accessors);
  ;; this module imports $Range OPAQUELY and drives it through those helpers. The
  ;; three flavours (excl / incl / from) are distinct nominal types over the one
  ;; struct -- the $type_id carries the flavour, so there is no `incl` field.
  (import "rt/types.wat" "Type" (type $Type (sub any)))
  (import "rt/types.wat" "type_arena_id"
    (func $type_arena_id (param (ref $Type)) (result i32)))
  (import "rt/types.wat" "new_based_type"
    (func $new_based_type (param (ref i31)) (param (ref null $Type)) (result (ref $Type))))
  (import "rt/types.wat" "new_tuple_type"
    (func $new_tuple_type (param (ref i31)) (param (ref null $Type)) (param (ref null $List)) (result (ref $Type))))
  (import "rt/types.wat" "type_id_of"
    (func $type_id_of (param (ref null any)) (result i32)))
  (import "rt/types.wat" "new_range2"
    (func $new_range2 (param i32) (param (ref any)) (param (ref any)) (result (ref any))))
  (import "rt/types.wat" "new_range1"
    (func $new_range1 (param i32) (param (ref any)) (result (ref any))))
  (import "rt/types.wat" "range_start"
    (func $ty_range_start (param (ref null any)) (result (ref any))))
  (import "rt/types.wat" "range_end"
    (func $ty_range_end (param (ref null any)) (result (ref null any))))
  (import "rt/types.wat" "register_range_base"
    (func $register_range_base (param i32)))

  ;; Func imports
  (import "rt/apply.wat" "apply_1" (func $apply_1 (;apply-ctx;) (param (ref null any)) (param $val (ref any)) (param $cont (ref null any))))
  (import "rt/int.wat"  "fmt" (func $int_fmt (param (ref $Int)) (result (ref $Str))))
  (import "rt/str.wat"  "from_bytes" (func $str_from_bytes
    (param (ref $ByteArray)) (result (ref $Str))))
  (import "rt/str.wat"  "bytes" (func $str_bytes
    (param (ref $Str)) (result (ref $ByteArray))))


  ;; A range VALUE is a $Tuple instance of a flavour type; $Range is an opaque
  ;; handle for it (the tuple internals live in types.wat).
  (import "rt/list.wat" "List" (type $List (sub any)))


  ;; -- Flavour type singletons ----------------------------------------------
  ;;
  ;; A base `Range` (reserved word 154) plus three flavour types deriving from
  ;; it: RangeExcl / RangeIncl / RangeFrom. `Range _` matches any flavour via the
  ;; is_instance base-chain walk; each flavour is a distinct nominal type so
  ;; userland can impl protocols per flavour. Minted at bootstrap (register_*).

  (global $type_Range     (mut (ref null $Type)) (ref.null none))
  (global $type_RangeExcl (mut (ref null $Type)) (ref.null none))
  (global $type_RangeIncl (mut (ref null $Type)) (ref.null none))
  (global $type_RangeFrom (mut (ref null $Type)) (ref.null none))

  (func $register_RangeTypes (@pub)
    (if (ref.is_null (global.get $type_Range))
      (then
        ;; Base `Range` (reserved word 154) is a plain nominal type for the
        ;; `range _` guard. The three flavours are TUPLE types deriving from it,
        ;; so their instances ($Tuple, payload [start, end] / [start]) destructure
        ;; positionally -- `(RangeExcl s, e) = r`. Null $positionals: arity is not
        ;; enforced at destructure. Flavours carry a null-name symbol (userland
        ;; names come from std/range.fnk).
        (global.set $type_Range
          (call $new_based_type (ref.i31 (i32.const 154)) (ref.null none)))
        (global.set $type_RangeExcl
          (call $new_tuple_type (ref.i31 (i32.const 0)) (call $RangeType) (ref.null none)))
        (global.set $type_RangeIncl
          (call $new_tuple_type (ref.i31 (i32.const 0)) (call $RangeType) (ref.null none)))
        (global.set $type_RangeFrom
          (call $new_tuple_type (ref.i31 (i32.const 0)) (call $RangeType) (ref.null none)))
        ;; tell types.wat the base Range id so is_range can base-chain-check.
        (call $register_range_base (call $type_arena_id (call $RangeType))))))

  (func $RangeType (@pub) (result (ref $Type)) (ref.as_non_null (global.get $type_Range)))
  (func $RangeExcl (@pub) (result (ref $Type)) (ref.as_non_null (global.get $type_RangeExcl)))
  (func $RangeIncl (@pub) (result (ref $Type)) (ref.as_non_null (global.get $type_RangeIncl)))
  (func $RangeFrom (@pub) (result (ref $Type)) (ref.as_non_null (global.get $type_RangeFrom)))


  ;; -- Construction ---------------------------------------------------------

  ;; range_excl(start, end) → exclusive range (RangeExcl $Tuple, payload [s, e])
  (func $excl (@pub)
    (param $start (ref $I64)) (param $end (ref $I64))
    (result (ref any))
    (ref.cast (ref any)
      (call $new_range2
        (call $type_arena_id (call $RangeExcl))
        (local.get $start)
        (local.get $end))))

  ;; range_incl(start, end) → inclusive range (RangeIncl $Tuple, payload [s, e])
  (func $incl (@pub)
    (param $start (ref $I64)) (param $end (ref $I64))
    (result (ref any))
    (ref.cast (ref any)
      (call $new_range2
        (call $type_arena_id (call $RangeIncl))
        (local.get $start)
        (local.get $end))))

  ;; range_from(start) → open-end range (RangeFrom $Tuple, payload [s])
  (func $from (@pub)
    (param $start (ref $I64))
    (result (ref any))
    (ref.cast (ref any)
      (call $new_range1
        (call $type_arena_id (call $RangeFrom))
        (local.get $start))))


  ;; -- Membership -----------------------------------------------------------

  ;; op_in(val, range) → 1 if val is in range, 0 otherwise.
  ;;
  ;; For exclusive: start <= val < end
  ;; For inclusive: start <= val <= end
  ;;
  ;; Both bounds and val are $I64 — non-int operands trap at the cast.
  (func $op_in (@impl "std/operators.fnk:op_in" $I64 $Range)
    (param $val (ref $I64)) (param $range (ref any))
    (result i32)
    (local $end_ref (ref null $I64))
    (local $v i64)
    (local $s i64)
    (local $e i64)

    (local.set $v (struct.get $I64 $ival (local.get $val)))
    (local.set $s (struct.get $I64 $ival (ref.cast (ref $I64) (call $ty_range_start (local.get $range)))))

    ;; start <= val
    (if (i32.eqz (i64.le_s (local.get $s) (local.get $v)))
      (then (return (i32.const 0)))
    )

    ;; Open-end (RangeFrom): end is null, no upper bound check.
    (local.set $end_ref (ref.cast (ref null $I64) (call $ty_range_end (local.get $range))))
    (if (ref.is_null (local.get $end_ref))
      (then (return (i32.const 1)))
    )

    (local.set $e (struct.get $I64 $ival (ref.as_non_null (local.get $end_ref))))

    ;; Inclusive (RangeIncl): val <= end. Exclusive (RangeExcl): val < end.
    (if (call $is_incl (local.get $range))
      (then (return (i64.le_s (local.get $v) (local.get $e))))
    )
    (i64.lt_s (local.get $v) (local.get $e))
  )

  ;; op_not_in(val, range) → 1 if val is NOT in range, 0 otherwise
  (func $op_not_in (@impl "std/operators.fnk:op_notin" $I64 $Range)
    (param $val (ref $I64)) (param $range (ref any))
    (result i32)
    (i32.eqz (call $op_in (local.get $val) (local.get $range)))
  )


  ;; -- Accessors ------------------------------------------------------------

  ;; start(range) → start bound as $I64
  (func $start (@pub)
    (param $range (ref any))
    (result (ref $I64))
    (ref.cast (ref $I64) (call $ty_range_start (local.get $range))))

  ;; end(range) → end bound as $I64, or null for open-end.
  (func $end (@pub)
    (param $range (ref any))
    (result (ref null $I64))
    (ref.cast (ref null $I64) (call $ty_range_end (local.get $range))))

  ;; is_incl(range) → 1 if inclusive (a RangeIncl instance), else 0. Derived from
  ;; the $type_id -- inclusivity is the flavour type, not a stored flag.
  (func $is_incl (@pub)
    (param $range (ref any))
    (result i32)
    (i32.eq
      (call $type_id_of (local.get $range))
      (call $type_arena_id (call $RangeIncl))))


  ;; -- Structural equality --------------------------------------------
  ;;
  ;; Two ranges are equal iff same inclusivity, same start, and same end
  ;; (both open, or both closed with equal bounds). Bounds are $I64, so
  ;; compared on the raw i64 field. Direct-style — used by the == operator's
  ;; $Range arm and by deep_eq for ranges nested in collections.
  (func $range_deep_eq (@pub)
    (param $a (ref any)) (param $b (ref any)) (result i32)
    (local $ea (ref null $I64))
    (local $eb (ref null $I64))

    ;; flavour (type) must match -- RangeExcl != RangeIncl != RangeFrom
    (if (i32.ne
          (call $type_id_of (local.get $a))
          (call $type_id_of (local.get $b)))
      (then (return (i32.const 0))))

    ;; start bounds must match
    (if (i64.ne
          (struct.get $I64 $ival (ref.cast (ref $I64) (call $ty_range_start (local.get $a))))
          (struct.get $I64 $ival (ref.cast (ref $I64) (call $ty_range_start (local.get $b)))))
      (then (return (i32.const 0))))

    ;; end bounds: both open (null) or both closed with equal value
    (local.set $ea (ref.cast (ref null $I64) (call $ty_range_end (local.get $a))))
    (local.set $eb (ref.cast (ref null $I64) (call $ty_range_end (local.get $b))))
    (if (i32.ne
          (ref.is_null (local.get $ea))
          (ref.is_null (local.get $eb)))
      (then (return (i32.const 0))))
    (if (ref.is_null (local.get $ea))
      (then (return (i32.const 1))))
    (i64.eq
      (struct.get $I64 $ival (ref.as_non_null (local.get $ea)))
      (struct.get $I64 $ival (ref.as_non_null (local.get $eb)))))


  ;; -- CPS wrappers ---------------------------------------------------------
  ;;
  ;; User-imported via `import 'std/range.fnk'`. Wrap direct-style ctors
  ;; in CPS so they fit the user calling convention.
  ;;
  ;; ctx convention: each wrapper takes $ctx and forwards it to the cont.
  ;; Range construction itself is a pure $I64-typed kernel — no
  ;; user-callbacks reachable — so ctx is not consulted for dispatch.

  (func $cps_excl (@pub) (@impl "std/range.fnk:excl")
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $excl
        (ref.cast (ref $I64) (local.get $a))
        (ref.cast (ref $I64) (local.get $b)))
      (local.get $cont)))

  (func $cps_incl (@pub) (@impl "std/range.fnk:incl")
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $incl
        (ref.cast (ref $I64) (local.get $a))
        (ref.cast (ref $I64) (local.get $b)))
      (local.get $cont)))

  (func $cps_from (@pub) (@impl "std/range.fnk:from")
      (param $ctx (ref null any))  ;; TODO ctx: not consulted
    (param $a (ref null any)) (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $from
        (ref.cast (ref $I64) (local.get $a)))
      (local.get $cont)))

  ;; Format a $Range as "start..end" (exclusive) or "start...end"
  ;; (inclusive). Bounds rendered via int.wat:fmt; bytes are
  ;; concatenated locally and wrapped via str.wat:from_bytes.
  (func $fmt (@pub) (@impl "std/str.fnk:fmt" $Range) (param $range (ref any)) (result (ref $Str))
    (local $end_ref (ref null $I64))
    (local $start_str (ref $Str))
    (local $end_str (ref $Str))
    (local $start_bytes (ref $ByteArray))
    (local $end_bytes (ref $ByteArray))
    (local $start_len i32)
    (local $end_len i32)
    (local $dot_len i32)
    (local $total i32)
    (local $buf (ref $ByteArray))
    (local $pos i32)
    (local $i i32)

    (local.set $start_str (call $int_fmt (call $start (local.get $range))))
    (local.set $start_bytes (call $str_bytes (local.get $start_str)))
    (local.set $start_len (array.len (local.get $start_bytes)))

    ;; Default: empty end (open-end). Overwritten if range has end bound.
    (local.set $end_bytes (array.new $ByteArray (i32.const 0) (i32.const 0)))
    (local.set $end_len (i32.const 0))
    (local.set $dot_len (i32.const 2))

    (local.set $end_ref (call $end (local.get $range)))
    (if (ref.is_null (local.get $end_ref))
      (then)
      (else
        (local.set $end_str (call $int_fmt (ref.as_non_null (local.get $end_ref))))
        (local.set $end_bytes (call $str_bytes (local.get $end_str)))
        (local.set $end_len (array.len (local.get $end_bytes)))
        ;; Dot count: 2 for exclusive, 3 for inclusive.
        (local.set $dot_len
          (if (result i32) (call $is_incl (local.get $range))
            (then (i32.const 3))
            (else (i32.const 2))))))

    (local.set $total
      (i32.add (i32.add (local.get $start_len) (local.get $dot_len))
        (local.get $end_len)))
    (local.set $buf (array.new $ByteArray (i32.const 0) (local.get $total)))

    ;; Copy start bytes.
    (local.set $pos (i32.const 0))
    (local.set $i (i32.const 0))
    (block $s_done (loop $s_copy
      (br_if $s_done (i32.ge_u (local.get $i) (local.get $start_len)))
      (array.set $ByteArray (local.get $buf) (local.get $pos)
        (array.get_u $ByteArray (local.get $start_bytes) (local.get $i)))
      (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $s_copy)))

    ;; Write dots: 0x2E = '.'
    (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x2E))
    (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
    (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x2E))
    (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
    (if (i32.eq (local.get $dot_len) (i32.const 3))
      (then
        (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x2E))
        (local.set $pos (i32.add (local.get $pos) (i32.const 1)))))

    ;; Copy end bytes.
    (local.set $i (i32.const 0))
    (block $e_done (loop $e_copy
      (br_if $e_done (i32.ge_u (local.get $i) (local.get $end_len)))
      (array.set $ByteArray (local.get $buf) (local.get $pos)
        (array.get_u $ByteArray (local.get $end_bytes) (local.get $i)))
      (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $e_copy)))

    (return_call $str_from_bytes (local.get $buf)))

  ;; repr — same as fmt for ranges.
  (func $repr (@pub) (@impl "std/repr.fnk:repr" $Range)
    (param $range (ref any)) (result (ref $Str))
    (return_call $fmt (local.get $range)))

)
