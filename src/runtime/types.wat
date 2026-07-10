;; Types -- runtime representation of user-declared types.
;;
;; A `type:`/`enum:`/`union:` declaration mints a `$Type` value at runtime
;; (types are first-class, runtime-first; comptime erasure is the end-state, not
;; iteration 1). `$Type` is the reified type-value the design calls for: the same
;; nominal-wrapper shape as $Opaque (rt/opaque.wat), extended with an
;; introspection key.
;;
;; Name: a `$Type` carries a `$name` symbol (a tagged i31, rt/symbols.wat) --
;; the interned id of its declared ident (`Foo` in `Foo = type: ...`). The
;; renderer resolves it to a source name in-band via `symbol_to_str` (repr /
;; errors), no host round-trip. An anonymous declaration (`type _` used inline
;; as a field type, never bound) carries the null-name symbol (id 0). A symbol
;; cannot carry a source span; type declarations have no diagnostic that points
;; at the declaration site, so no source location is held.

(module

  (import "rt/apply.wat" "apply_1"
    (func $apply_1 (param (ref null any)) (param $result (ref null any)) (param $cont (ref null any))))
  ;; Universal closure dispatcher -- used to invoke a generic type's `$new`
  ;; builder (a closure over the type-params) when applying a GENERIC type.
  (import "rt/apply.wat" "apply_3"
    (func $apply_3 (param (ref null any)) (param (ref null any)) (param (ref null any))))
  (import "rt/apply.wat" "args_head"
    (func $args_head (param (ref null any)) (result (ref null any))))
  (import "rt/apply.wat" "args_tail"
    (func $args_tail (param (ref null any)) (result (ref null any))))
  (import "rt/apply.wat" "args_prepend"
    (func $args_prepend (param (ref null any)) (param (ref any)) (result (ref any))))
  ;; Build the `$new` closure for a generic type: wraps the builder so applying
  ;; the generic runs it and stamps the built type's `$type` back-link.
  (import "rt/apply.wat" "make_generic_ctor"
    (func $make_generic_ctor
      (param (ref null any)) (param (ref null any))
      (result (ref null any))))
  ;; Host panic with a reason code (PanicReason wire values, ir.rs). Used by the
  ;; tagged/spaced construction guards: a form that does not match the type's
  ;; flavour traps with a user-facing message. Never returns.
  (import "rt/interop.wat" "panic"
    (func $panic (param i32)))
  ;; Closure machinery: every type's value-constructor `$new` is a $Closure whose
  ;; func is a shared flavour ctor ($_rec_ctor/...) and whose single capture is the
  ;; type itself (K). type_apply just apply_3's `$new`, so the ctor reads K from
  ;; captures[0]. apply.wat owns these types; types.wat mints the closures.
  (import "rt/apply.wat" "Closure" (type $Closure (sub (struct
    (field $func funcref)
    (field $captures (ref null $Captures))))))
  (import "rt/apply.wat" "Captures" (type $Captures (array (mut (ref null any)))))
  (import "rt/apply.wat" "Fn3" (type $Fn3 (func
    (param (ref null any)) (param (ref null any)) (param (ref null any)))))
  ;; The `str` intrinsic: its native WASM type + its reified $Type singleton.
  ;; is_instance bridges a $Str VALUE to the `str` guard via `ref.eq $StrType ->
  ;; ref.test (ref $Str)`. (str.wat imports types.wat too; the linker resolves
  ;; the cycle -- runtime wat "imports" are link-time cross-refs.)
  (import "rt/str.wat" "Str" (type $Str (sub any)))
  (import "rt/str.wat" "StrType" (func $StrType (result (ref $Type))))
  ;; The numeric intrinsics, bridged the same way: `int` -> ref.test (ref $Int)
  ;; (matches $I64/$U64 via subtyping), `float` -> ref.test (ref $F64).
  (import "rt/int.wat" "Int" (type $Int (sub any)))
  (import "rt/int.wat" "IntType" (func $IntType (result (ref $Type))))
  (import "rt/float.wat" "F64" (type $F64 (sub any)))
  (import "rt/float.wat" "FloatType" (func $FloatType (result (ref $Type))))
  ;; `bool` has no struct rep -- a boolean is a bare i31 (0/1). Its membership
  ;; test is therefore a VALUE test (ref.test i31 + word in {0,1}), not a
  ;; `ref.test` against a struct type; is_instance has the dedicated arm.
  (import "rt/bool.wat" "BoolType" (func $BoolType (result (ref $Type))))
  ;; `set` is reified too, but is a CONSTRUCTOR-type: bridged the same way for
  ;; guards (`ref.eq (SetType) -> ref.test (ref $Set)`), while its `$new` builds sets.
  (import "rt/set.wat" "Set" (type $Set (sub any)))
  (import "rt/set.wat" "SetType" (func $SetType (result (ref $Type))))
  (import "rt/dict.wat" "Dict" (type $Dict (sub any)))
  ;; Direct-style dict helpers: build an empty fields dict and add entries.
  (import "rt/dict.wat" "_dict_new"
    (func $dict_new (result (ref $Dict))))
  (import "rt/dict.wat" "_set_field"
    (func $dict_set_field (param (ref null any)) (param (ref null any)) (param (ref null any)) (result (ref null any))))
  (import "rt/dict.wat" "rec_deep_eq"
    (func $dict_deep_eq (param (ref $Dict)) (param (ref $Dict)) (result i32)))
  (import "rt/dict.wat" "copy_by_keys"
    (func $dict_copy_by_keys (param (ref null any)) (param (ref null any)) (result (ref $Dict))))
  (import "rt/list.wat" "List" (type $List (sub any)))
  (import "rt/list.wat" "empty" (func $list_empty (result (ref $List))))
  (import "rt/list.wat" "list_head" (func $list_head (param (ref $List)) (result (ref any))))
  (import "rt/list.wat" "list_tail" (func $list_tail (param (ref $List)) (result (ref $List))))
  (import "rt/list.wat" "is_empty" (func $list_is_empty (param (ref $List)) (result i32)))
  (import "rt/list.wat" "prepend"
    (func $list_prepend (param (ref any)) (param (ref $List)) (result (ref $List))))
  (import "rt/list.wat" "concat"
    (func $list_concat (param (ref $List)) (param (ref $List)) (result (ref $List))))
  (import "rt/list.wat" "list_deep_eq"
    (func $list_deep_eq (param (ref $List)) (param (ref $List)) (result i32)))
  ;; Union members are a $Set ("union is just a set"); eq delegates to set eq.
  (import "rt/set.wat" "Set" (type $Set (sub any)))
  (import "rt/set.wat" "impl_empty" (func $set_empty (result (ref $Set))))
  (import "rt/set.wat" "impl_set"
    (func $set_add (param (ref $Set)) (param (ref eq)) (result (ref $Set))))
  (import "rt/set.wat" "op_eq"
    (func $set_eq (param (ref $Set)) (param (ref $Set)) (result i32)))
  (import "rt/set.wat" "op_in"
    (func $set_in (param (ref $Set)) (param (ref eq)) (result i32)))


  ;; -- $Type and flavour subtypes -------------------------------------
  ;;
  ;; A type is a `$base`-chain of nodes. `$Type` is the shared CORE every flavour
  ;; carries: the `$name` symbol and the `$base` link (`..Super`, or the previous
  ;; node in a multi-level decl; null at the chain root). Flavour is a SUBTYPE,
  ;; discriminated by `br_on_cast` -- not a $kind tag and not inferred from
  ;; collection emptiness:
  ;;   $RecType   -- named fields. `$fields` is the FULL name->field-type $Dict
  ;;                 (base's fields + own, built by copying base.fields then
  ;;                 set'ing own; HAMT structural sharing keeps the copy cheap).
  ;;   $TupleType -- positional. `$positionals` is the field-type $List.
  ;;   $FnType    -- a callable shape (`fn A, B: R`). SIBLING of TupleType, not a
  ;;                 subtype: a fn type is not a tuple. `$params` is the arg-type
  ;;                 $List (reverse-stored, readers reverse); `$result` the result
  ;;                 type. Describes a shape; never applied to construct a value.
  ;; A bare `type _` / chain root is a plain `$Type` (unit); it carries the tuple
  ;; value-ctor, so a payload-less case (`None`) applied as `None {}` builds an
  ;; empty tuple instance.
  ;; `$type`  -- the DESCRIPTOR: for a type produced by applying a generic, the
  ;;             generic it was made from (its classifier). Null for directly-
  ;;             declared types (root/self for now). Drives generic guards.
  ;; `$new`   -- the CONSTRUCTOR: a $Closure every $Type carries. Applying a $Type
  ;;             apply_3's `$new` (type_apply). For a CONCRETE type it builds a
  ;;             value ($Rec/$Tuple/$FnInst, or a native $Set for `set`); for a
  ;;             GENERIC type it builds a concrete type (and self-stamps its
  ;;             `$type` back-link). One field, one uniform apply -- no flavour
  ;;             switch, no genericity null-check. A field (not a subtype): a
  ;;             generic `type T:` body is still a record/tuple, so the constructor
  ;;             lives ON the structure subtype, not as a sibling of it.
  ;; `$id` -- the type's dense arena id (stamped by register_type). Bridges
  ;; values to types: a value's type tag is this i32 (a scalar, not a traced
  ;; ref), resolved to the $Type via the id-indexed arena table.
  ;; `$generic` -- 0 for a directly-declared (concrete) type, 1 once
  ;; `type_set_new` makes it generic (its `$new` builds a concrete type, not an
  ;; instance). Lets the apply path allow a generic rec-type to be applied
  ;; positionally (`Foo int` binds params) while a CONCRETE rec-type applied
  ;; positionally is an error (rec types construct only via the tagged `Foo{..}`
  ;; form). A field, not a subtype, so it flips in place during accretion. Every
  ;; `sub $Type` below (incl $Union / $Enum) must repeat it in prefix order.
  (type $Type (@pub) (sub (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
  )))
  (type $RecType (@pub) (sub $Type (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
    (field $fields (mut (ref null $Dict)))
  )))
  (type $TupleType (@pub) (sub $Type (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
    ;; Positional field-types, in REVERSE declaration order (cons-prepend);
    ;; readers reverse.
    (field $positionals (mut (ref null $List)))
  )))
  (type $FnType (@pub) (sub $Type (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
    ;; Argument types, in REVERSE declaration order (cons-prepend); readers
    ;; reverse. Null until the first param is accreted.
    (field $params (mut (ref null $List)))
    ;; Result type. Null until set by fn_type_result.
    (field $result (mut (ref null $Type)))
  )))


  ;; -- Instances -------------------------------------------------------
  ;;
  ;; A typed instance is its nominal $type ref + a payload. Flavour is a
  ;; SUBTYPE (so the payload is statically typed): $Rec wraps a $Dict, $Tuple
  ;; wraps a $List. Apply on a $Type builds one of these (see type_apply).
  ;; Iteration 1: field values stored as-is (no per-field constructor yet).
  ;; `$type_id` -- the dense arena id of this instance's nominal type. The
  ;; value->type tag is this SCALAR (not a traced ref), so instance churn costs
  ;; no GC edge. get_type resolves it to the `$Type` via the arena table.
  (type $Inst (@pub) (sub (struct
    (field $type_id (mut i32))
  )))
  (type $Rec (@pub) (sub $Inst (struct
    (field $type_id (mut i32))
    (field $rec_payload (ref $Dict))
  )))
  (type $Tuple (@pub) (sub $Inst (struct
    (field $type_id (mut i32))
    (field $tup_payload (ref $List))
  )))
  ;; $FnInst -- a function instance: its $FnType + the closure it wraps. The
  ;; payload is the closure ref (held as anyref since $Closure lives in
  ;; apply.wat); apply.wat unwraps and casts it to call. A user fn is an
  ;; instance like $Rec/$Tuple, but callable: apply_3 has a $FnInst arm.
  (type $FnInst (@pub) (sub $Inst (struct
    (field $type_id (mut i32))
    (field $fn_payload (ref any))
  )))


  ;; -- type_set_new ----------------------------------------------------
  ;;
  ;; Make a type GENERIC: its `$new` becomes a generic-ctor closure wrapping
  ;; `builder` (a closure over the type-params) with the type itself. Applying the
  ;; type (`Foo u8`) then runs the builder to PRODUCE A CONCRETE TYPE, stamping
  ;; that type's `$type` back-link to this generic (make_generic_ctor). Overwrites
  ;; the value-ctor `$new` a flavour mint would have set -- a generic's apply
  ;; builds a type, not a value. Cont-taking; tail-applies cont with the (now
  ;; generic) type. (ctx, type, builder, cont).
  (func $type_set_new (@pub) (@impl "rt/types.wat:type_set_new")
    (param $ctx (ref null any))
    (param $type (ref null any)) (param $builder (ref null any))
    (param $cont (ref null any))
    (local $t (ref $Type))
    (local.set $t (ref.cast (ref $Type) (local.get $type)))
    (struct.set $Type $new (local.get $t)
      (call $make_generic_ctor (local.get $builder) (local.get $t)))
    (struct.set $Type $generic (local.get $t) (i32.const 1))
    (return_call $apply_1 (local.get $ctx) (local.get $t) (local.get $cont)))


  ;; -- type_set_ctor ---------------------------------------------------
  ;;
  ;; Overwrite a type's value-constructor `$new` with `ctor` (a $Closure). For an
  ;; intrinsic type whose native rep has its own constructor: set.wat mints its
  ;; $SetType via new_unit_type (which gives the default tuple ctor), then calls
  ;; this to install the set ctor. Keeps the $Type layout private to types.wat --
  ;; set.wat holds `$Type` opaquely. (t, ctor) -> t.
  (func $type_set_ctor (@pub)
      (param $t (ref null any)) (param $ctor (ref null any)) (result (ref null any))
    (struct.set $Type $new (ref.cast (ref $Type) (local.get $t)) (local.get $ctor))
    (local.get $t))


  ;; -- type_set_type_field ---------------------------------------------
  ;;
  ;; Stamp a type's `$type` descriptor (the generic that produced it) and return
  ;; the type. Used by the generic-application back-link: apply.wat's stamp cont
  ;; calls this on the type a generic's `$new` builder just produced, recording
  ;; `result.$type = the generic` so a `Foo` guard recognizes `Foo u8` instances.
  ;; apply.wat owns the cont/closure mechanics ($Closure is concrete there);
  ;; types.wat owns the $Type struct mutation. (t, generic) -> t.
  (func $type_set_type_field (@pub)
      (param $t (ref null any)) (param $generic (ref null any))
      (result (ref null any))
    (struct.set $Type $type
      (ref.cast (ref $Type) (local.get $t))
      (ref.cast (ref $Type) (local.get $generic)))
    (local.get $t))


  ;; -- type arena ------------------------------------------------------
  ;;
  ;; A dense, growable table mapping a type's `$id` -> its `$Type`. Every minted
  ;; type registers here and is stamped with its id. Values bridge to types via
  ;; the id (a scalar tag, not a traced ref); type_table_get resolves id ->
  ;; $Type. Grow-by-copy (WasmGC arrays are fixed-length; mirrors dict.wat's
  ;; HAMT copy-on-write).
  (type $TypeTable (array (mut (ref null $Type))))
  (global $type_table (mut (ref null $TypeTable)) (ref.null none))
  ;; Type-ids start at 1: id 0 is RESERVED as the "no type" sentinel. The
  ;; protocol-dispatch key packs up to three type-ids into one i64 (16 bits
  ;; each) and uses 0 in a slot to mean "no arg of this arity", so a real
  ;; type must never carry id 0. Slot 0 of the arena stays null.
  (global $type_count (mut i32) (i32.const 1))

  ;; register_type(t) -> t. Append `t` to the table (growing if full), stamp its
  ;; `$id`, bump the count. Returns `t` (now carrying its id) for chaining.
  (func $register_type (@pub)
    (param $t (ref $Type)) (result (ref $Type))
    (local $tbl (ref $TypeTable))
    (local $id i32)
    (local $cap i32)
    (local $new (ref $TypeTable))
    ;; Lazily allocate the table on first registration (cap 64).
    (if (ref.is_null (global.get $type_table))
      (then
        (global.set $type_table (array.new $TypeTable (ref.null none) (i32.const 64)))))
    (local.set $tbl (ref.as_non_null (global.get $type_table)))
    (local.set $id (global.get $type_count))
    (local.set $cap (array.len (local.get $tbl)))
    ;; Grow-by-copy when full: double, copy existing, swap.
    (if (i32.ge_u (local.get $id) (local.get $cap))
      (then
        (local.set $new
          (array.new $TypeTable (ref.null none) (i32.mul (local.get $cap) (i32.const 2))))
        (array.copy $TypeTable $TypeTable
          (local.get $new) (i32.const 0) (local.get $tbl) (i32.const 0) (local.get $cap))
        (global.set $type_table (local.get $new))
        (local.set $tbl (local.get $new))))
    (struct.set $Type $id (local.get $t) (local.get $id))
    (array.set $TypeTable (local.get $tbl) (local.get $id) (local.get $t))
    (global.set $type_count (i32.add (local.get $id) (i32.const 1)))
    (local.get $t))

  ;; new_unit_type(name) -> a fresh registered unit $Type carrying `name`.
  ;; Direct-style (no ctx/cont), for runtime bootstrap that mints intrinsic type
  ;; singletons before any user code (e.g. str.wat's $StrType, registered in the
  ;; module (start)). `new_type` is the CPS user-facing mint; this is its
  ;; direct-style core, callable outside a continuation. Owns the `struct.new
  ;; $Type` (the struct is private to this module), so intrinsic modules mint
  ;; through here rather than reaching into the layout.
  ;; A unit $Type is still constructible: a payload-less enum case (`None`) or a
  ;; bare `type _` applied as `None {}` builds a $Tuple whose payload is the (here
  ;; empty) real-args list -- the same instance the old flavour default produced.
  ;; So unit mints carry the tuple value-ctor. (Intrinsic singletons -- str/int/
  ;; float -- are guards, never applied, so their `$new` is inert.) Mint-then-
  ;; attach, like the flavour helpers, so the closure captures a registered K.
  (func $new_unit_type (@pub) (param $name (ref i31)) (result (ref $Type))
    (local $t (ref $Type))
    (local.set $t
      (call $register_type
        (struct.new $Type
          (local.get $name)
          (i32.const 0)                    ;; $id (stamped by register_type)
          (ref.null none) (ref.null none)  ;; $type, $new
          (ref.null none)                  ;; $base
          (i32.const 0))))                 ;; $generic (0 = concrete)
    (struct.set $Type $new (local.get $t)
      (call $make_ctor (ref.func $_tuple_ctor) (local.get $t)))
    (local.get $t))

  ;; new_based_type(name, base) -> a fresh registered plain $Type deriving from
  ;; `base` (null for a root). For nominal guard/dispatch-only intrinsics that
  ;; are never applied to build a value (their instance is constructed by native
  ;; syntax, e.g. the three range flavours built by `..`/`...`): `$new` stays
  ;; inert. The $base link lets is_instance's chain-walk satisfy a base guard
  ;; (a `Range _` matches any flavour), mirroring rec/tuple typed subtypes.
  (func $new_based_type (@pub)
    (param $name (ref i31)) (param $base (ref null $Type)) (result (ref $Type))
    (call $register_type
      (struct.new $Type
        (local.get $name)
        (i32.const 0)                    ;; $id (stamped by register_type)
        (ref.null none) (ref.null none)  ;; $type, $new
        (local.get $base)                ;; $base
        (i32.const 0))))                 ;; $generic (0 = concrete)

  ;; -- flavour mint helpers --------------------------------------------
  ;;
  ;; Low-level minters for the three constructible flavours. Each owns the sole
  ;; `struct.new` for its flavour + registration + attaching the value-ctor to
  ;; `$new`, so the struct layout and its constructor are set in ONE place.
  ;; Direct-style: callers (accretion ops) supply name, base, and the payload.

  ;; new_rec_type(name, base, fields) -> a fresh registered $RecType, with its
  ;; value-ctor closure attached to `$new`. Mint-then-attach: register first (to
  ;; stamp `$id` and give the closure a stable K to capture), then set `$new` to
  ;; `$_rec_ctor` closed over the type itself.
  (func $new_rec_type
    (param $name (ref i31)) (param $base (ref null $Type)) (param $fields (ref null $Dict))
    (result (ref $Type))
    (local $t (ref $Type))
    (local.set $t
      (call $register_type
        (struct.new $RecType
          (local.get $name)
          (i32.const 0)                    ;; $id
          (ref.null none) (ref.null none)  ;; $type, $new
          (local.get $base)                ;; $base
          (i32.const 0)                    ;; $generic (0 = concrete)
          (local.get $fields))))
    (struct.set $Type $new (local.get $t)
      (call $make_ctor (ref.func $_rec_ctor) (local.get $t)))
    (local.get $t))

  ;; -- base Rec type singleton -----------------------------------------
  ;;
  ;; The `rec` type reifies the built-in record as a first-class $Type, so a
  ;; `{}` literal is a $Rec instance of it (not a bare $Dict). Stop-gap: every
  ;; rec shares this one base type; per-literal anonymous structural types
  ;; (fields inferred) come with inference. NAME: reserved `rec` symbol -- id 20
  ;; -> (20 << 3) | 0b010 = 162; MUST equal reserved_symbol_word("rec").
  ;; Registered at start (rt/start.wat) before any rec is built.
  (global $type_RecType (mut (ref null $Type)) (ref.null none))

  (func $register_RecType (@pub)
    (if (ref.is_null (global.get $type_RecType))
      (then
        (global.set $type_RecType
          (call $new_rec_type (ref.i31 (i32.const 162))
            (ref.null none) (ref.null none))))))

  ;; RecType() -> the base `rec` type-singleton. Imported into std/rec.fnk as
  ;; `rec`; every `{}` record is a $Rec instance of it, so get_type/is_instance
  ;; resolve records through the uniform $Inst path (no bare-$Dict special case).
  (func $RecType (@pub) (result (ref $Type))
    (ref.as_non_null (global.get $type_RecType)))

  ;; wrap_rec(dict) -> a $Rec instance of the base rec type wrapping `dict`.
  ;; The single place a bare $Dict payload becomes a first-class record value;
  ;; dict.wat's $_rec_new calls this so `{}` enters the type system as an $Inst.
  (func $wrap_rec (@pub) (param $dict (ref null any)) (result (ref any))
    (struct.new $Rec
      (struct.get $Type $id (call $RecType))
      (ref.cast (ref $Dict) (local.get $dict))))

  ;; rec_payload(x) -> the $Dict backing a record. A $Rec (userland `{}`) yields
  ;; its wrapped payload; a bare $Dict (internal runtime dict) passes through.
  ;; The unwrap dict.wat ops use so they operate on the $Dict regardless.
  (func $rec_payload (@pub) (param $x (ref null any)) (result (ref any))
    (if (ref.test (ref $Rec) (local.get $x))
      (then (return
        (ref.as_non_null (struct.get $Rec $rec_payload (ref.cast (ref $Rec) (local.get $x)))))))
    (ref.as_non_null (local.get $x)))

  ;; is_base_rec(x) -> 1 if x is a $Rec of the base (anonymous) rec type -- a
  ;; plain `{}` record, as opposed to a typed `Foo{..}` instance. Lets the
  ;; formatter render `{...}` for base recs but keep the nominal name for typed.
  (func $is_base_rec (@pub) (param $x (ref null any)) (result i32)
    (if (i32.eqz (ref.test (ref $Rec) (local.get $x)))
      (then (return (i32.const 0))))
    (i32.eq
      (struct.get $Inst $type_id (ref.cast (ref $Inst) (local.get $x)))
      (struct.get $Type $id (call $RecType))))

  ;; -- Base tuple type (parallels the base rec type above) -------------
  ;; Reserved `tuple` symbol -> word (21<<3)|0b010 = 170. Registered at bootstrap
  ;; before any tuple is built. Stop-gap: every `[...]` literal is a $Tuple of
  ;; this single base type; `list` (variable arity / statically-unknowable shape)
  ;; is discriminated out later, once inference can decide it.
  (global $type_TupleType (mut (ref null $Type)) (ref.null none))

  (func $register_TupleType (@pub)
    (if (ref.is_null (global.get $type_TupleType))
      (then
        (global.set $type_TupleType
          (call $new_tuple_type (ref.i31 (i32.const 170))
            (ref.null none) (ref.null none))))))

  ;; TupleType() -> the base `tuple` type-singleton. Imported into std/tuple.fnk
  ;; as `tuple`; every `[...]` literal is a $Tuple instance of it, so get_type/
  ;; is_instance resolve tuples through the uniform $Inst path (no bare-$List
  ;; special case).
  (func $TupleType (@pub) (result (ref $Type))
    (ref.as_non_null (global.get $type_TupleType)))

  ;; wrap_tuple(list) -> a $Tuple instance of the base tuple type wrapping `list`.
  ;; The single place a bare $List payload becomes a first-class tuple value;
  ;; list.wat's seq ops call this so `[...]` enters the type system as an $Inst.
  (func $wrap_tuple (@pub) (param $list (ref null any)) (result (ref any))
    (struct.new $Tuple
      (struct.get $Type $id (call $TupleType))
      (ref.cast (ref $List) (local.get $list))))

  ;; tup_payload(x) -> the $List backing a tuple. A $Tuple (userland `[...]`)
  ;; yields its wrapped payload; a bare $List (internal runtime list) passes
  ;; through. The unwrap list.wat ops use so they operate on the $List regardless.
  (func $tup_payload (@pub) (param $x (ref null any)) (result (ref any))
    (if (ref.test (ref $Tuple) (local.get $x))
      (then (return
        (ref.as_non_null (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $x)))))))
    (ref.as_non_null (local.get $x)))

  ;; -- $Range construction / accessors ---------------------------------
  ;; types.wat owns the $Range struct surface (the struct is defined here for
  ;; WasmGC supertype ordering), so range.wat drives ranges through these
  ;; helpers and imports $Range only opaquely.

  ;; A range is a $Tuple instance of a flavour tuple-type (RangeExcl / RangeIncl
  ;; carry positionals [start, end]; RangeFrom carries [start]). So a range
  ;; destructures positionally like any typed tuple -- `(RangeExcl s, e) = r`.
  ;; These helpers build/read the payload $List; range.wat drives ranges through
  ;; them without touching the tuple internals.

  ;; new_range2(type_id, start, end) -> a $Tuple of flavour `type_id`, payload
  ;; [start, end]. For RangeExcl / RangeIncl.
  (func $new_range2 (@pub)
    (param $type_id i32) (param $start (ref any)) (param $end (ref any))
    (result (ref any))
    (struct.new $Tuple
      (local.get $type_id)
      (call $list_prepend (local.get $start)
        (call $list_prepend (local.get $end) (call $list_empty)))))

  ;; new_range1(type_id, start) -> a $Tuple of flavour `type_id`, payload
  ;; [start]. For RangeFrom (open).
  (func $new_range1 (@pub)
    (param $type_id i32) (param $start (ref any))
    (result (ref any))
    (struct.new $Tuple
      (local.get $type_id)
      (call $list_prepend (local.get $start) (call $list_empty))))

  ;; is_range(x) -> 1 if x is a range value: a $Tuple whose flavour type derives
  ;; from the base `Range`. (Ranges are typed tuples, so this is an instance/
  ;; base-chain check, not a wasm-type test.) The base `Range` singleton is held
  ;; by range.wat; types.wat learns its arena id via register_range_base.
  (global $range_base_id (mut i32) (i32.const -1))
  (func $register_range_base (@pub) (param $id i32)
    (global.set $range_base_id (local.get $id)))
  (func $is_range (@pub) (param $x (ref null any)) (result i32)
    (if (i32.eqz (ref.test (ref $Tuple) (local.get $x)))
      (then (return (i32.const 0))))
    ;; walk the flavour type's base chain looking for the base Range id
    (return (call $type_base_chain_has
      (call $get_type (local.get $x))
      (global.get $range_base_id))))

  ;; type_base_chain_has(t, id) -> 1 if `t` or any of its $base ancestors has
  ;; arena id `id`. Shared base-chain walk (is_instance uses the same shape).
  (func $type_base_chain_has (param $t (ref null $Type)) (param $id i32) (result i32)
    (local $cur (ref null $Type))
    (local.set $cur (local.get $t))
    (block $done
      (loop $walk
        (br_if $done (ref.is_null (local.get $cur)))
        (if (i32.eq (call $type_arena_id (ref.as_non_null (local.get $cur))) (local.get $id))
          (then (return (i32.const 1))))
        (local.set $cur (struct.get $Type $base (ref.as_non_null (local.get $cur))))
        (br $walk)))
    (i32.const 0))

  ;; range_start(r) / range_end(r) -> the bounds from the tuple payload. `end` is
  ;; null for an open (RangeFrom) range (single-element payload).
  (func $range_start (@pub) (param $r (ref null any)) (result (ref any))
    (call $list_head
      (ref.cast (ref $List) (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $r))))))

  (func $range_end (@pub) (param $r (ref null any)) (result (ref null any))
    (local $tail (ref $List))
    (local.set $tail
      (call $list_tail
        (ref.cast (ref $List) (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $r))))))
    (if (call $list_is_empty (local.get $tail))
      (then (return (ref.null none))))
    (call $list_head (local.get $tail)))

  ;; is_base_tuple(x) -> 1 if x is a $Tuple of the base tuple type -- a plain
  ;; `[...]` literal, as opposed to a typed `Foo(..)` instance. Lets the
  ;; formatter render `[...]` for base tuples but keep the nominal name for typed.
  (func $is_base_tuple (@pub) (param $x (ref null any)) (result i32)
    (if (i32.eqz (ref.test (ref $Tuple) (local.get $x)))
      (then (return (i32.const 0))))
    (i32.eq
      (struct.get $Inst $type_id (ref.cast (ref $Inst) (local.get $x)))
      (struct.get $Type $id (call $TupleType))))

  ;; project_base_rec(x) -> x cast to the base rec type. A $Rec (typed `Foo{..}`
  ;; or already-base `{}`) is re-wrapped as a base $Rec, dropping any nominal
  ;; tag (the `{..}` pattern names no type, so it projects to base). Anything
  ;; that is NOT a $Rec (a bare $Dict, an $Enum, ...) passes through unchanged,
  ;; so is_rec_like still classifies those. Idempotent on a base rec.
  (func $project_base_rec (@pub) (param $x (ref null any)) (result (ref null any))
    (if (ref.test (ref $Rec) (local.get $x))
      (then (return (call $wrap_rec (call $rec_payload (local.get $x))))))
    (local.get $x))

  ;; project_base_tuple(x) -> x cast to the base tuple type. Mirrors
  ;; project_base_rec: a $Tuple is re-wrapped as a base $Tuple; a bare $List
  ;; (or $Set, ...) passes through so is_seq_like still classifies it.
  (func $project_base_tuple (@pub) (param $x (ref null any)) (result (ref null any))
    (if (ref.test (ref $Tuple) (local.get $x))
      (then (return (call $wrap_tuple (call $tup_payload (local.get $x))))))
    (local.get $x))

  ;; new_tuple_type(name, base, positionals) -> a fresh registered $TupleType,
  ;; with its value-ctor closure ($_tuple_ctor over K) attached to `$new`.
  (func $new_tuple_type
    (param $name (ref i31)) (param $base (ref null $Type)) (param $positionals (ref null $List))
    (result (ref $Type))
    (local $t (ref $Type))
    (local.set $t
      (call $register_type
        (struct.new $TupleType
          (local.get $name)
          (i32.const 0)                    ;; $id
          (ref.null none) (ref.null none)  ;; $type, $new
          (local.get $base)                ;; $base
          (i32.const 0)                    ;; $generic (0 = concrete)
          (local.get $positionals))))
    (struct.set $Type $new (local.get $t)
      (call $make_ctor (ref.func $_tuple_ctor) (local.get $t)))
    (local.get $t))

  ;; new_fn_type_raw(name) -> a fresh registered $FnType (null base/params/result),
  ;; with its value-ctor closure ($_fn_ctor over K) attached to `$new`.
  (func $new_fn_type_raw
    (param $name (ref i31)) (result (ref $Type))
    (local $t (ref $Type))
    (local.set $t
      (call $register_type
        (struct.new $FnType
          (local.get $name)
          (i32.const 0)                    ;; $id
          (ref.null none) (ref.null none)  ;; $type, $new
          (ref.null none)                  ;; $base
          (i32.const 0)                    ;; $generic (0 = concrete)
          (ref.null none) (ref.null none)))) ;; $params, $result
    (struct.set $Type $new (local.get $t)
      (call $make_ctor (ref.func $_fn_ctor) (local.get $t)))
    (local.get $t))

  ;; type_table_get(id) -> the $Type at `id`, or null if out of range.
  (func $type_table_get (@pub)
    (param $id i32) (result (ref null $Type))
    (if (result (ref null $Type))
      (i32.ge_u (local.get $id) (global.get $type_count))
      (then (ref.null none))
      (else (array.get $TypeTable (ref.as_non_null (global.get $type_table)) (local.get $id)))))


  ;; -- new_type --------------------------------------------------------
  ;;
  ;; Mint a fresh `$Type`. Called directly by codegen (not a first-class fink
  ;; value): the lowering supplies the `$name` symbol (the declared ident's
  ;; interned id, or the null-name symbol for an anonymous `type _`).
  ;; Op calling convention: (ctx, name, cont) -- tail-applies cont with the
  ;; new type value. Starts with an empty fields dict.
  (func $new_type (@pub) (@impl "rt/types.wat:new_type")
    (param $ctx (ref null any))
    (param $name (ref null any))
    (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $new_unit_type (ref.cast (ref i31) (local.get $name)))
      (local.get $cont)))


  ;; -- type_set_field --------------------------------------------------
  ;;
  ;; Add a named field to the type under construction. CONSTRUCT-OR-ACCRETE:
  ;;   - current is a $RecType -> set the field on its (own) $fields dict.
  ;;   - else -> construct a NEW $RecType based on the current node, seeded with
  ;;     the FULL field set (current's fields if it is a $RecType, else empty),
  ;;     then set this field. HAMT structural sharing keeps the seed copy cheap.
  ;; Cont-taking; tail-applies cont with the (possibly new) node. (key, val) are
  ;; the field name and its type value.
  (func $type_set_field (@pub) (@impl "rt/types.wat:type_set_field")
    (param $ctx (ref null any))
    (param $type (ref null any)) (param $key (ref null any)) (param $val (ref null any))
    (param $cont (ref null any))
    (local $t (ref $Type))
    (local $rt (ref $RecType))
    (local $base_fields (ref null $Dict))
    (local.set $t (ref.cast (ref $Type) (local.get $type)))
    ;; Already a $RecType: set the field in place.
    (if (ref.test (ref $RecType) (local.get $t))
      (then
        (local.set $rt (ref.cast (ref $RecType) (local.get $t)))
        (struct.set $RecType $fields (local.get $rt)
          (ref.cast (ref $Dict)
            (call $dict_set_field
              (struct.get $RecType $fields (local.get $rt))
              (local.get $key) (local.get $val))))
        (return_call $apply_1 (local.get $ctx) (local.get $rt) (local.get $cont))))
    ;; Otherwise wrap: new $RecType based on the base rec type, so every record
    ;; type IS-A `rec` (the guard's base-walk reaches RecType). The seed node
    ;; (`type _`) is a bare classifier with no fields; the base rec type is the
    ;; right structural parent.
    (return_call $apply_1
      (local.get $ctx)
      (call $new_rec_type
        (struct.get $Type $name (local.get $t))
        (call $RecType)                  ;; $base -- all rec types derive from `rec`
        (ref.cast (ref $Dict)
          (call $dict_set_field (call $dict_new) (local.get $key) (local.get $val))))
      (local.get $cont)))


  ;; -- type_push -------------------------------------------------------
  ;;
  ;; Append a positional (tuple) field-type. CONSTRUCT-OR-ACCRETE:
  ;;   - current is a $TupleType -> cons-prepend onto its $positionals.
  ;;   - else -> construct a new $TupleType based on the current node, seeded with
  ;;     [val]. (Tuple inheritance/splice handled in type_inherit; here the wrap
  ;;     starts a fresh positional run on the current node as base.)
  ;; $positionals is reverse-stored (cons-prepend); readers reverse.
  ;; Cont-taking; tail-applies cont with the (possibly new) node. (ctx, type, val, cont).
  (func $type_push (@pub) (@impl "rt/types.wat:type_push")
    (param $ctx (ref null any))
    (param $type (ref null any)) (param $val (ref null any))
    (param $cont (ref null any))
    (local $t (ref $Type))
    (local $tt (ref $TupleType))
    (local.set $t (ref.cast (ref $Type) (local.get $type)))
    (if (ref.test (ref $TupleType) (local.get $t))
      (then
        (local.set $tt (ref.cast (ref $TupleType) (local.get $t)))
        (struct.set $TupleType $positionals (local.get $tt)
          (call $list_prepend
            (ref.cast (ref any) (local.get $val))
            (ref.cast (ref $List) (struct.get $TupleType $positionals (local.get $tt)))))
        (return_call $apply_1 (local.get $ctx) (local.get $tt) (local.get $cont))))
    (return_call $apply_1
      (local.get $ctx)
      (call $new_tuple_type
        (struct.get $Type $name (local.get $t))
        (call $TupleType)                ;; $base -- all tuple types derive from `tuple`
        (call $list_prepend (ref.cast (ref any) (local.get $val)) (call $list_empty)))
      (local.get $cont)))


  ;; -- new_fn_type / fn_type_param / fn_type_result --------------------
  ;;
  ;; A function type (`fn A, B: R`). Minted by accretion, mirroring the tuple
  ;; family: new_fn_type seeds an empty `$FnType` (carrying its name); each
  ;; fn_type_param cons-prepends an arg type onto `$params` (reverse-stored,
  ;; readers reverse); fn_type_result sets `$result`. All cont-taking.

  ;; new_fn_type(ctx, name, cont) -- mint an empty `$FnType` (null params/result).
  (func $new_fn_type (@pub) (@impl "rt/types.wat:new_fn_type")
    (param $ctx (ref null any))
    (param $name (ref null any))
    (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $new_fn_type_raw (ref.cast (ref i31) (local.get $name)))
      (local.get $cont)))

  ;; fn_type_param(ctx, fntype, param_type, cont) -- cons-prepend an arg type.
  (func $fn_type_param (@pub) (@impl "rt/types.wat:fn_type_param")
    (param $ctx (ref null any))
    (param $fntype (ref null any)) (param $param (ref null any))
    (param $cont (ref null any))
    (local $ft (ref $FnType))
    (local $params (ref $List))
    (local.set $ft (ref.cast (ref $FnType) (local.get $fntype)))
    (local.set $params
      (if (result (ref $List)) (ref.is_null (struct.get $FnType $params (local.get $ft)))
        (then (call $list_empty))
        (else (ref.cast (ref $List) (struct.get $FnType $params (local.get $ft))))))
    (struct.set $FnType $params (local.get $ft)
      (call $list_prepend (ref.cast (ref any) (local.get $param)) (local.get $params)))
    (return_call $apply_1 (local.get $ctx) (local.get $ft) (local.get $cont)))

  ;; fn_type_result(ctx, fntype, result_type, cont) -- set the result type.
  (func $fn_type_result (@pub) (@impl "rt/types.wat:fn_type_result")
    (param $ctx (ref null any))
    (param $fntype (ref null any)) (param $result (ref null any))
    (param $cont (ref null any))
    (local $ft (ref $FnType))
    (local.set $ft (ref.cast (ref $FnType) (local.get $fntype)))
    (struct.set $FnType $result (local.get $ft)
      (ref.cast (ref $Type) (local.get $result)))
    (return_call $apply_1 (local.get $ctx) (local.get $ft) (local.get $cont)))


  ;; -- type read accessors (for rendering) -----------------------------
  ;;
  ;; Direct-style reads of a type's renderable parts. str.wat owns the string
  ;; building; these expose the $Type fields it needs without str.wat reaching
  ;; into the struct layout. (t) -> field.

  ;; type_name_sym(t) -> the type's $name symbol (any $Type flavour).
  (func $type_name_sym (@pub)
    (param $t (ref null any)) (result (ref i31))
    (struct.get $Type $name (ref.cast (ref $Type) (local.get $t))))

  ;; is_fn_type(t) -> 1 if t is a $FnType, else 0.
  (func $is_fn_type (@pub)
    (param $t (ref null any)) (result i32)
    (ref.test (ref $FnType) (local.get $t)))

  ;; fn_type_params(t) -> the arg-type $List (reverse-stored), or null if empty.
  (func $fn_type_params (@pub)
    (param $t (ref null any)) (result (ref null any))
    (struct.get $FnType $params (ref.cast (ref $FnType) (local.get $t))))

  ;; fn_type_result(t) -> the result type, or null if unset.
  (func $fn_type_result_of (@pub)
    (param $t (ref null any)) (result (ref null any))
    (struct.get $FnType $result (ref.cast (ref $FnType) (local.get $t))))

  ;; type_arena_id(t) -> the dense i32 arena id of a $Type. This is the
  ;; scalar used to key protocol dispatch (see rt/protocols.wat register/
  ;; resolve). For a value's type, use type_id_of.
  (func $type_arena_id (@pub)
    (param $t (ref null any)) (result i32)
    (struct.get $Type $id (ref.cast (ref $Type) (local.get $t))))

  ;; type_id_of(val) -> the dense i32 arena id of a value's nominal type.
  ;; Resolves the value's $Type via get_type, then reads its arena id.
  (func $type_id_of (@pub)
    (param $val (ref null any)) (result i32)
    (call $type_arena_id (call $get_type (local.get $val))))

  ;; fn_param_type_id(fntype, idx) -> the arena id of the idx-th parameter
  ;; type of a $FnType. `$params` is REVERSE-stored (cons-prepended), so a
  ;; declared `fn A, B:` yields the list [B, A]; idx is the position in that
  ;; stored (reversed) order -- idx 0 is the LAST declared param. Callers
  ;; (register/resolve) must use the same convention on both sides so the
  ;; packed key matches; they need not un-reverse.
  (func $fn_param_type_id (@pub)
    (param $fntype (ref null any)) (param $idx i32) (result i32)
    (local $lst (ref $List))
    (local $i i32)
    (local.set $lst
      (ref.cast (ref $List)
        (struct.get $FnType $params (ref.cast (ref $FnType) (local.get $fntype)))))
    (local.set $i (local.get $idx))
    (block $done
      (loop $walk
        (br_if $done (i32.eqz (local.get $i)))
        (local.set $lst (call $list_tail (local.get $lst)))
        (local.set $i (i32.sub (local.get $i) (i32.const 1)))
        (br $walk)))
    (call $type_arena_id (call $list_head (local.get $lst))))


  ;; -- type_inherit ----------------------------------------------------
  ;;
  ;; `..Base` spread. Construct a NEW node based on `base`, with `base`'s flavour
  ;; (RUNTIME br_cast of base) and members copied in (full-set):
  ;;   - base is $TupleType -> new $TupleType base:base, positionals = base's
  ;;     (cons-list; structural share).
  ;;   - base is $RecType   -> new $RecType   base:base, fields = base's $Dict
  ;;     (HAMT structural share -- the new type carries the full inherited set).
  ;;   - base is a unit $Type -> remain unit-based (new $Type base:base); a later
  ;;     field/positional will wrap it via type_set_field/type_push.
  ;; The prior `type` node (a fresh unit seed at chain start) is replaced by this
  ;; base-derived node. The new node keeps the DERIVED type's own `$name` (read
  ;; off `$type`, the prior seed -- e.g. `FooBar`), NOT base's: a derived type
  ;; reprs under its own name. Cont-taking. (ctx, type, base, cont).
  (func $type_inherit (@pub) (@impl "rt/types.wat:type_inherit")
    (param $ctx (ref null any))
    (param $type (ref null any)) (param $base (ref null any))
    (param $cont (ref null any))
    (local $b (ref $Type))
    (local $bt (ref $TupleType))
    (local $br (ref $RecType))
    (local $u (ref $Type))
    (local $name (ref i31))
    (local.set $b (ref.cast (ref $Type) (local.get $base)))
    (local.set $name
      (struct.get $Type $name (ref.cast (ref $Type) (local.get $type))))
    ;; Tuple base.
    (if (ref.test (ref $TupleType) (local.get $b))
      (then
        (local.set $bt (ref.cast (ref $TupleType) (local.get $b)))
        (return_call $apply_1
          (local.get $ctx)
          (call $new_tuple_type
            (local.get $name)
            (local.get $b)                   ;; $base
            (struct.get $TupleType $positionals (local.get $bt)))
          (local.get $cont))))
    ;; Rec base.
    (if (ref.test (ref $RecType) (local.get $b))
      (then
        (local.set $br (ref.cast (ref $RecType) (local.get $b)))
        (return_call $apply_1
          (local.get $ctx)
          (call $new_rec_type
            (local.get $name)
            (local.get $b)                   ;; $base
            (struct.get $RecType $fields (local.get $br)))
          (local.get $cont))))
    ;; Unit base: new unit node based on it. Carries the tuple value-ctor (as
    ;; every unit type does) via new_unit_type, then re-parents to `$b`.
    (local.set $u (call $new_unit_type (local.get $name)))
    (struct.set $Type $base (local.get $u) (local.get $b))
    (return_call $apply_1
      (local.get $ctx)
      (local.get $u)
      (local.get $cont)))


  ;; -- $Union ----------------------------------------------------------
  ;;
  ;; An open union IS a type (has a name, usable as a field type), so it
  ;; subtypes $Type and adds $members: a $Set of member type-refs ("union is
  ;; just a set"). Two unions are equal iff their member SETS are equal --
  ;; structural, order-independent -- so union eq delegates to set eq.
  ;; Inherits $Type's fields as the struct prefix (WasmGC rule).
  (type $Union (@pub) (sub $Type (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
    (field $members (mut (ref null $Set)))
  )))


  ;; -- new_union -------------------------------------------------------
  ;;
  ;; Mint a fresh `$Union` with an empty member set. Seed constructor, same
  ;; `$name`-symbol convention as new_type. (ctx, name, cont).
  (func $new_union (@pub) (@impl "rt/types.wat:new_union")
    (param $ctx (ref null any))
    (param $name (ref null any))
    (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $register_type
        (struct.new $Union
          (ref.cast (ref i31) (local.get $name))
          (i32.const 0)                    ;; $id
          (ref.null none) (ref.null none)  ;; $type, $new
          (ref.null none)                  ;; $base
          (i32.const 0)                    ;; $generic (0 = concrete)
          (call $set_empty)))
      (local.get $cont)))


  ;; -- union_add -------------------------------------------------------
  ;;
  ;; Add a member type-ref to the union's member set. Cont-taking accretion.
  ;; (ctx, union, member, cont).
  (func $union_add (@pub) (@impl "rt/types.wat:union_add")
    (param $ctx (ref null any))
    (param $union (ref null any)) (param $member (ref null any))
    (param $cont (ref null any))
    (local $u (ref $Union))
    (local.set $u (ref.cast (ref $Union) (local.get $union)))
    (struct.set $Union $members (local.get $u)
      (call $set_add
        (ref.cast (ref $Set) (struct.get $Union $members (local.get $u)))
        (ref.cast (ref eq) (local.get $member))))
    (return_call $apply_1
      (local.get $ctx)
      (local.get $u)
      (local.get $cont)))


  ;; -- union_eq --------------------------------------------------------
  ;;
  ;; Two unions are equal iff their member sets are equal. Delegates to set eq
  ;; (structural, order-independent). Direct-style: (a, b) -> i32.
  (func $union_eq (@pub)
    (param $a (ref $Union)) (param $b (ref $Union)) (result i32)
    (call $set_eq
      (ref.cast (ref $Set) (struct.get $Union $members (local.get $a)))
      (ref.cast (ref $Set) (struct.get $Union $members (local.get $b)))))


  ;; -- is_union_member -------------------------------------------------
  ;;
  ;; Membership test for a union guard: is `val` an instance of any member
  ;; type? An instance belongs to the union iff its type -- or any type in
  ;; its `$base` chain -- is a member. Reuses the set's synchronous key
  ;; lookup (`op_in`, a HAMT `has`) instead of iterating members: walk the
  ;; instance's type chain and probe each link against the member set.
  ;; Non-instances are never members.
  (func $is_union_member (@pub) (@impl "rt/types.wat:is_union_member")
    (param $val (ref null any)) (param $union (ref null any)) (result i32)
    (local $members (ref $Set))
    (local $t (ref null $Type))
    (if (i32.eqz (ref.test (ref $Inst) (local.get $val)))
      (then (return (i32.const 0))))
    (local.set $members
      (ref.cast (ref $Set)
        (struct.get $Union $members (ref.cast (ref $Union) (local.get $union)))))
    (local.set $t
      (call $get_type (local.get $val)))
    (block $done
      (loop $walk
        (br_if $done (ref.is_null (local.get $t)))
        (if (call $set_in (local.get $members) (ref.cast (ref eq) (local.get $t)))
          (then (return (i32.const 1))))
        (local.set $t (struct.get $Type $base (local.get $t)))
        (br $walk)))
    (i32.const 0))


  ;; -- hash_i31 --------------------------------------------------------
  ;;
  ;; $Type identity hash. A type's identity IS its dense arena `$id` (the same
  ;; key `type_id_eq` compares on), so the hash is just that id: small,
  ;; non-negative, and well-distributed across the HAMT trie. Needed so $Type
  ;; values can be $Set members (union members). Covers all $Type subtypes.
  (func $hash_i31 (@pub) (param $t (ref $Type)) (result i32)
    (struct.get $Type $id (local.get $t)))


  ;; -- $Enum -----------------------------------------------------------
  ;;
  ;; A closed enum IS a type (a namespace value, usable as a field type), so it
  ;; subtypes $Type and adds $cases: a name -> member-type $Dict (an enum is "a
  ;; namespace = a record"). Inherits $Type's fields as the struct prefix.
  (type $Enum (@pub) (sub $Type (struct
    (field $name (ref i31))
    (field $id (mut i32))
    (field $type (mut (ref null $Type)))
    (field $new (mut (ref null any)))
    (field $base (mut (ref null $Type)))
    (field $generic (mut i32))
    (field $cases (mut (ref null $Dict)))
  )))


  ;; -- new_enum --------------------------------------------------------
  ;;
  ;; Mint a fresh `$Enum` with an empty cases dict. Seed constructor.
  ;; (ctx, name, cont).
  (func $new_enum (@pub) (@impl "rt/types.wat:new_enum")
    (param $ctx (ref null any))
    (param $name (ref null any))
    (param $cont (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (call $register_type
        (struct.new $Enum
          (ref.cast (ref i31) (local.get $name))
          (i32.const 0)                    ;; $id
          (ref.null none) (ref.null none)  ;; $type, $new
          (ref.null none)                  ;; $base
          (i32.const 0)                    ;; $generic (0 = concrete)
          (call $dict_new)))
      (local.get $cont)))


  ;; -- enum_add --------------------------------------------------------
  ;;
  ;; Add a case (name -> member-type) to an enum. Cont-taking accretion
  ;; (mirrors type_set_field). (ctx, enum, name, member_type, cont).
  (func $enum_add (@pub) (@impl "rt/types.wat:enum_add")
    (param $ctx (ref null any))
    (param $enum (ref null any)) (param $name (ref null any)) (param $member (ref null any))
    (param $cont (ref null any))
    (local $e (ref $Enum))
    (local.set $e (ref.cast (ref $Enum) (local.get $enum)))
    ;; Link the case type's $base to the enum, so a case instance IS-A its enum:
    ;; is_instance walks the instance's type chain (Some -> Opt), letting the
    ;; enum itself guard any of its cases (`Opt o = Opt.Some {...}`) via the
    ;; existing $Type guard arm -- the enum analogue of union membership.
    (struct.set $Type $base
      (ref.cast (ref $Type) (local.get $member))
      (local.get $e))
    (struct.set $Enum $cases (local.get $e)
      (ref.cast (ref $Dict)
        (call $dict_set_field
          (struct.get $Enum $cases (local.get $e))
          (local.get $name)
          (local.get $member))))
    (return_call $apply_1
      (local.get $ctx)
      (local.get $e)
      (local.get $cont)))


  ;; -- enum_cases ------------------------------------------------------
  ;;
  ;; The enum's case dict (name -> case-type). `Enum.Case` member access reads
  ;; a case type out of here (op_dot delegates to dict lookup on this). Keeps
  ;; the `$cases` field internal to types.wat; callers get the $Dict.
  (func $enum_cases (@pub) (@impl "rt/types.wat:enum_cases")
    (param $enum (ref null any)) (result (ref null any))
    (struct.get $Enum $cases (ref.cast (ref $Enum) (local.get $enum))))


  ;; -- value constructors ----------------------------------------------
  ;;
  ;; A type's `$new` is a $Closure whose func is one of these shared $Fn3 ctors
  ;; and whose single capture is the type K itself. type_apply just apply_3's
  ;; `$new`, so each ctor reads K from captures[0], the cont from args-head, and
  ;; the real args from args-tail (the Fn3 convention). One ctor per flavour;
  ;; new_rec_type/new_tuple_type/new_fn_type_raw attach the matching closure.

  ;; captures[0] of a value-ctor closure is the type K it constructs instances of.
  (func $ctor_type (param $caps (ref null any)) (result (ref $Type))
    (ref.cast (ref $Type)
      (array.get $Captures (ref.cast (ref $Captures) (local.get $caps)) (i32.const 0))))

  ;; $_rec_ctor(caps=[K], ctx, args) -> $Rec. The single real-arg is the $Dict.
  (elem declare func $_rec_ctor)
  (func $_rec_ctor (type $Fn3)
    (param $caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (struct.new $Rec
        (struct.get $Type $id (call $ctor_type (local.get $caps)))
        ;; The `Foo{..}` payload is built by a `{}` literal, now a $Rec -- unwrap
        ;; to its $Dict before re-tagging with the nominal type.
        (ref.cast (ref $Dict) (call $rec_payload (call $args_head (call $args_tail (local.get $args))))))
      (call $args_head (local.get $args))))

  ;; $_tuple_ctor(caps=[K], ctx, args) -> $Tuple. The real-args list is the payload.
  (elem declare func $_tuple_ctor)
  (func $_tuple_ctor (type $Fn3)
    (param $caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (struct.new $Tuple
        (struct.get $Type $id (call $ctor_type (local.get $caps)))
        (ref.cast (ref $List) (call $args_tail (local.get $args))))
      (call $args_head (local.get $args))))

  ;; $_fn_ctor(caps=[K], ctx, args) -> $FnInst. The single real-arg is the closure
  ;; being tagged (a user fn `Foo fn a: ...`); apply_3 has the $FnInst arm.
  (elem declare func $_fn_ctor)
  (func $_fn_ctor (type $Fn3)
    (param $caps (ref null any)) (param $ctx (ref null any)) (param $args (ref null any))
    (return_call $apply_1
      (local.get $ctx)
      (struct.new $FnInst
        (struct.get $Type $id (call $ctor_type (local.get $caps)))
        (ref.as_non_null (call $args_head (call $args_tail (local.get $args)))))
      (call $args_head (local.get $args))))

  ;; tag_fn(type, closure) -> $FnInst -- tag `closure` as an instance of `type`,
  ;; the raw form of what `$_fn_ctor` does on a fn-type application. Used by the
  ;; protocol dispatcher: a `protocol P` closure is tagged with P's type-id so
  ;; the dispatcher is a genuine typed function (a `P` guard recognizes it),
  ;; not a bare closure. `type` may be a generic $Type (e.g. OpPlus) -- only its
  ;; arena id is read; no fn-type shape is required.
  (func $tag_fn (@pub)
      (param $type (ref null any)) (param $closure (ref null any)) (result (ref any))
    (struct.new $FnInst
      (struct.get $Type $id (ref.cast (ref $Type) (local.get $type)))
      (ref.as_non_null (local.get $closure))))

  ;; is_generic_type(t) -> i32 -- read the `$generic` flag. 1 once type_set_new
  ;; has made the type generic (applying it binds params -> a concrete type),
  ;; else 0. Lets other modules (protocols.wat) allow a generic rec-type to be
  ;; destructured/applied positionally while a concrete one is an error.
  (func $is_generic_type (@pub) (param $t (ref null any)) (result i32)
    (struct.get $Type $generic (ref.cast (ref $Type) (local.get $t))))

  ;; make_ctor(func, K) -> a $Closure wrapping `func` with K as its sole capture.
  (func $make_ctor (param $func funcref) (param $k (ref $Type)) (result (ref null any))
    (struct.new $Closure
      (local.get $func)
      (array.new_fixed $Captures 1 (local.get $k))))


  ;; -- type_apply ------------------------------------------------------
  ;;
  ;; The spaced-application entry: `apply_3` routes here when the callee is a
  ;; $Type. Forwards to the type's `$new` closure (cont at args-head, real args
  ;; in the tail -- the ctor peels them), EXCEPT a concrete rec type has no
  ;; positional form: it constructs only via the tagged `Foo{..}` form
  ;; (apply_tagged), so applying one positionally is a user error. A GENERIC rec
  ;; type is fine -- `Foo int` binds type-params, building a concrete type.
  ;; (args, ctx, type).
  (func $type_apply (@pub)
    (param $args (ref null any))
    (param $ctx (ref null any))
    (param $type (ref null any))
    (if (ref.test (ref $RecType) (local.get $type))
      (then
        (if (i32.eqz (struct.get $Type $generic (ref.cast (ref $Type) (local.get $type))))
          (then (call $panic (i32.const 2))))))  ;; RecTypePositional
    (return_call $apply_3
      (local.get $args)
      (local.get $ctx)
      (struct.get $Type $new (ref.cast (ref $Type) (local.get $type)))))

  ;; -- apply_tagged_rec / apply_tagged_tpl -----------------------------
  ;;
  ;; The tagged-construction entries: `Foo{..}` (rec) / `Foo[..]` (tuple), a type
  ;; name adjacent to a rec/seq literal, lower to a call here instead of apply_3.
  ;; Same (args, ctx, callee) shape as apply_3 -- only the guard differs. Tagged
  ;; is CONSTRUCTION-ONLY, so the head MUST be a type (a non-type head like
  ;; `foo{..}` on a plain fn traps TaggedOnNonType), and its flavour MUST match
  ;; the literal form (a rec tag on a non-rec type traps NotARecType; a tuple tag
  ;; on a non-tuple type traps NotATupleType). On a match, forward to the type's
  ;; `$new` to construct. Unlike spaced `type_apply`, a rec type under the rec tag
  ;; is CORRECT (tagged is the rec construction form), so no positional check.

  ;; `Foo{..}` -- rec-field construction. (args, ctx, callee).
  (func $apply_tagged_rec (@pub)
    (param $args (ref null any))
    (param $ctx (ref null any))
    (param $callee (ref null any))
    (if (i32.eqz (ref.test (ref $Type) (local.get $callee)))
      (then (call $panic (i32.const 5))))         ;; TaggedOnNonType
    (if (i32.and
          (i32.eqz (ref.test (ref $RecType) (local.get $callee)))
          (i32.eqz (call $is_generic_type (local.get $callee))))
      (then (call $panic (i32.const 3))))         ;; NotARecType
    (return_call $apply_3
      (local.get $args)
      (local.get $ctx)
      (struct.get $Type $new (ref.cast (ref $Type) (local.get $callee)))))

  ;; `Foo[..]` -- tuple construction. The literal's elements are SPREAD as the
  ;; constructor's positional args, so `Foo[1, 2]` builds a 2-tuple identical to
  ;; the spaced `Foo 1, 2` (NOT a 1-tuple wrapping the list). args = [cont, seq];
  ;; the tuple ctor reads its payload from the real args after the cont, so we
  ;; prepend the cont onto the seq (already a $List of the elements).
  ;; (args, ctx, callee).
  (func $apply_tagged_tpl (@pub)
    (param $args (ref null any))
    (param $ctx (ref null any))
    (param $callee (ref null any))
    (local $cont (ref null any))
    (local $seq (ref null any))
    (if (i32.eqz (ref.test (ref $Type) (local.get $callee)))
      (then (call $panic (i32.const 5))))         ;; TaggedOnNonType
    (if (i32.and
          (i32.eqz (ref.test (ref $TupleType) (local.get $callee)))
          (i32.eqz (call $is_generic_type (local.get $callee))))
      (then (call $panic (i32.const 4))))         ;; NotATupleType
    (local.set $cont (call $args_head (local.get $args)))
    ;; The spread `[...]` is a $Tuple wrapping a $List -- unwrap to the bare
    ;; $List the args ABI prepends onto.
    (local.set $seq  (call $tup_payload (call $args_head (call $args_tail (local.get $args)))))
    (return_call $apply_3
      (call $args_prepend
        (local.get $cont)
        (ref.cast (ref $List) (local.get $seq)))
      (local.get $ctx)
      (struct.get $Type $new (ref.cast (ref $Type) (local.get $callee)))))


  ;; -- is_instance -----------------------------------------------------
  ;;
  ;; Direct-style predicate: is `val` an instance of `type`? True when `val` is
  ;; a typed instance ($Inst) whose nominal $type is `type`. Walks the $base
  ;; chain so a subtype (`FooBar` with `..Foo`) satisfies a `Foo` guard.
  ;; Reuses the nominal half of inst_eq's identity model. (val, type) -> i32.
  (func $is_instance (@pub)
    (param $val (ref null any)) (param $type (ref null any)) (result i32)
    (local $t (ref null $Type))
    ;; A user-declared-type value is an $Inst: walk its type + $base chain,
    ;; comparing ids against `type`. At each node ALSO check its `$type`
    ;; descriptor: a concrete type built by applying a GENERIC carries `$type ->
    ;; the generic`, so `Foo u8` matches a `Foo` guard (the generic is the
    ;; classifier, not in the $base chain). An $Inst can NEVER be an intrinsic
    ;; (str/int/float/set keep a native rep, no $Inst wrapper), so this short-
    ;; circuits the intrinsic cascade below for the common case.
    (if (ref.test (ref $Inst) (local.get $val))
      (then
        (local.set $t (call $get_type (local.get $val)))
        (block $done
          (loop $walk
            (br_if $done (ref.is_null (local.get $t)))
            (if (call $type_id_eq (local.get $t) (local.get $type))
              (then (return (i32.const 1))))
            (if (i32.eqz (ref.is_null (struct.get $Type $type (local.get $t))))
              (then
                (if (call $type_id_eq
                      (struct.get $Type $type (local.get $t))
                      (local.get $type))
                  (then (return (i32.const 1))))))
            (local.set $t (struct.get $Type $base (local.get $t)))
            (br $walk)))
        (return (i32.const 0))))
    ;; Not an $Inst: either an intrinsic native-rep value, or a non-instance.
    ;; Intrinsic bridge: an intrinsic type keeps its native WASM rep, so
    ;; membership is a `ref.test` against that rep, selected by the intrinsic
    ;; singleton's identity. One `ref.eq` arm per intrinsic. `int` tests $Int
    ;; (matches $I64/$U64 via subtyping); `float` tests $F64.
    (if (ref.eq (ref.cast (ref eq) (local.get $type)) (call $StrType))
      (then (return (ref.test (ref $Str) (local.get $val)))))
    (if (ref.eq (ref.cast (ref eq) (local.get $type)) (call $IntType))
      (then (return (ref.test (ref $Int) (local.get $val)))))
    (if (ref.eq (ref.cast (ref eq) (local.get $type)) (call $FloatType))
      (then (return (ref.test (ref $F64) (local.get $val)))))
    (if (ref.eq (ref.cast (ref eq) (local.get $type)) (call $SetType))
      (then (return (ref.test (ref $Set) (local.get $val)))))
    ;; `bool` has no struct rep -- membership is a VALUE test: the value is an
    ;; i31 whose word is 0 (false) or 1 (true). A symbol is also an i31 but its
    ;; tagged word is >= 2 (tag 0b010), so it is excluded; an int is a $I64/$U64
    ;; struct, not an i31, so it is excluded too.
    (if (ref.eq (ref.cast (ref eq) (local.get $type)) (call $BoolType))
      (then
        (if (i32.eqz (ref.test (ref i31) (local.get $val)))
          (then (return (i32.const 0))))
        (return (i32.le_u
          (i31.get_u (ref.cast (ref i31) (local.get $val)))
          (i32.const 1)))))
    ;; Not an $Inst and not a known intrinsic: never an instance.
    (i32.const 0))


  ;; -- inst_payload ----------------------------------------------------
  ;;
  ;; Unwrap an instance to its bare structural payload ($Dict for $Rec, $List
  ;; for $Tuple). Reads (field access, destructure, spread) delegate through
  ;; this -- they are nominal-blind and strip the type. Identity is conferred
  ;; ONLY by a constructor, never recovered from a read.
  (func $inst_payload (@pub)
    (param $inst (ref null any)) (result (ref null any))
    (if (ref.test (ref $Rec) (local.get $inst))
      (then (return
        (struct.get $Rec $rec_payload (ref.cast (ref $Rec) (local.get $inst))))))
    (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $inst))))


  ;; -- get_type --------------------------------------------------------
  ;;
  ;; The single accessor for a value's nominal `$Type`. A user-declared-type
  ;; value is an $Inst carrying its type-id; every reader goes through here
  ;; instead of reading `$Inst.$type` directly, so the storage can later move
  ;; without touching call sites.
  ;;
  ;; Intrinsics (str/int/float/set/bool) keep a native WASM rep with no $Inst
  ;; wrapper, so their type is recovered by testing the rep and returning the
  ;; registered singleton -- the value->type inverse of is_instance's
  ;; type->value cascade (same intrinsic set, same singletons). This lets
  ;; value->type-id dispatch (protocol registry keying) work on scalars, not
  ;; just $Inst values.
  (func $get_type (@pub)
    (param $val (ref null any)) (result (ref $Type))
    (if (ref.test (ref $Inst) (local.get $val))
      (then
        (return
          (ref.as_non_null
            (call $type_table_get
              (struct.get $Inst $type_id (ref.cast (ref $Inst) (local.get $val))))))))
    (if (ref.test (ref $Str) (local.get $val))
      (then (return (call $StrType))))
    (if (ref.test (ref $Int) (local.get $val))
      (then (return (call $IntType))))
    (if (ref.test (ref $F64) (local.get $val))
      (then (return (call $FloatType))))
    (if (ref.test (ref $Set) (local.get $val))
      (then (return (call $SetType))))
    ;; bool: an i31 whose word is 0/1 (a symbol is an i31 with word >= 2).
    (if (ref.test (ref i31) (local.get $val))
      (then
        (if (i32.le_u (i31.get_u (ref.cast (ref i31) (local.get $val))) (i32.const 1))
          (then (return (call $BoolType))))))
    ;; Not an $Inst and not a known intrinsic: no nominal type (traps the
    ;; non-null cast, as before).
    (ref.as_non_null (ref.null $Type)))

  ;; type_id_eq(a, b) -> 1 if two types are the same, by their dense arena $id.
  ;; Replaces ref.eq for type identity: every $Type has a unique registered id,
  ;; so id-equality is identity-equality (and the integer is a cheaper key).
  (func $type_id_eq (@pub)
    (param $a (ref null any)) (param $b (ref null any)) (result i32)
    (i32.eq
      (struct.get $Type $id (ref.cast (ref $Type) (local.get $a)))
      (struct.get $Type $id (ref.cast (ref $Type) (local.get $b)))))


  ;; -- inst_type_name --------------------------------------------------
  ;;
  ;; The `$name` symbol of an instance's nominal type. The renderer (repr.wat)
  ;; reads this and feeds it to the symbol repr to source-quote the type name
  ;; (`Foo {bar: 1}`). A symbol word, so it routes through the same name
  ;; resolution any symbol uses -- types.wat owns no string machinery.
  (func $inst_type_name (@pub)
    (param $inst (ref null any)) (result (ref i31))
    (struct.get $Type $name
      (call $get_type (local.get $inst))))


  ;; -- project_inst ----------------------------------------------------
  ;;
  ;; Cast (downcast) `val` to `target` for a type-guard match: build a fresh
  ;; instance of `target` carrying exactly target's fields, copied from val's
  ;; payload. So `Foo foo = FooBar {bar,spam}` binds a real `Foo {bar}` (the
  ;; extra `spam` dropped), indistinguishable from a directly-constructed Foo.
  ;;   $RecType target -> $Rec{target, copy_by_keys(target.$fields, val_payload)}.
  ;;   else (tuple/unit -- positional projection deferred) -> val unchanged.
  ;; (val, target) -> projected instance.
  (func $project_inst (@pub)
    (param $val (ref null any)) (param $target (ref null any))
    (result (ref null any))
    (if (ref.test (ref $RecType) (local.get $target))
      (then
        ;; The base `rec` type has no field schema ($fields null): nothing to
        ;; project to, so a `rec _` guard passes the value through unchanged.
        (if (ref.is_null
              (struct.get $RecType $fields (ref.cast (ref $RecType) (local.get $target))))
          (then (return (local.get $val))))
        (return
          (struct.new $Rec
            (struct.get $Type $id (ref.cast (ref $Type) (local.get $target)))
            (call $dict_copy_by_keys
              (struct.get $RecType $fields (ref.cast (ref $RecType) (local.get $target)))
              (call $inst_payload (local.get $val)))))))
    (local.get $val))


  ;; -- inst_eq ---------------------------------------------------------
  ;;
  ;; Instance equality: NOMINAL (same $type, ref.eq) AND STRUCTURAL (payload
  ;; eq via the payload's own deep-eq). $Rec delegates to dict deep-eq, $Tuple
  ;; to list deep-eq. Different flavour or different $type -> not equal. (Since
  ;; types aren't enforced yet, this is the whole story: tag + delegate.)
  ;; Direct-style: (a, b) -> i32.
  (func $inst_eq (@pub)
    (param $a (ref $Inst)) (param $b (ref $Inst)) (result i32)
    ;; Nominal: same type (by arena id).
    (if (i32.eqz
          (call $type_id_eq (call $get_type (local.get $a))
                            (call $get_type (local.get $b))))
      (then (return (i32.const 0))))
    ;; Structural: delegate to the payload's deep-eq, by flavour.
    (if (ref.test (ref $Rec) (local.get $a))
      (then
        (if (i32.eqz (ref.test (ref $Rec) (local.get $b)))
          (then (return (i32.const 0))))
        (return (call $dict_deep_eq
          (struct.get $Rec $rec_payload (ref.cast (ref $Rec) (local.get $a)))
          (struct.get $Rec $rec_payload (ref.cast (ref $Rec) (local.get $b)))))))
    ;; Tuple.
    (if (i32.eqz (ref.test (ref $Tuple) (local.get $b)))
      (then (return (i32.const 0))))
    (return_call $list_deep_eq
      (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $a)))
      (struct.get $Tuple $tup_payload (ref.cast (ref $Tuple) (local.get $b)))))
)
