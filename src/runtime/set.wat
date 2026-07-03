;; Set — immutable hash set using HAMT trie structure
;;
;; WASM GC implementation using struct and array types.
;; Same trie structure as the HAMT (rec.wat) but leaves store only
;; keys, no values — halving per-entry memory.
;;
;; Design:
;;   - Branching factor 32 (5 bits per level, max 7 levels for 32-bit hash)
;;   - Each node has a 32-bit bitmap and a dense children array
;;   - Leaves store a single key (no value)
;;   - At max depth, hash collisions stored in flat collision nodes
;;   - Structural sharing on add/remove
;;
;; Value representation:
;;   - Keys are (ref eq) — non-nullable
;;   - Key equality uses ref.eq (identity) in phase 0. Will be extended
;;     to direct-style deep_eq supporting: i31ref, $Num, $Str.
;;     User-defined Eq via std-lib (CPS, future).
;;   - Hash: imported from hashing.wat (hash_i31). Dispatches on i31ref,
;;     $Num, $Str via br_on_cast.
;;
;; Type hierarchy:
;;
;;   $Set              ← opaque base
;;   └── $SetImpl      ← wrapper: single $SetNode field
;;
;; Exported functions:
;;    TODO: SetNode/SetImpl are internal, public interfaces should use Set.
;;      Or these functions should be made private _* .
;;   $new        : () -> (ref $SetNode)
;;   $set        : (ref $SetNode), (ref eq) -> (ref $SetNode)
;;   $has        : (ref $SetNode), (ref eq) -> i32
;;   $remove     : (ref $SetNode), (ref eq) -> (ref $SetNode)
;;   $size       : (ref $SetNode) -> i32
;;   $union      : (ref $SetNode), (ref $SetNode) -> (ref $SetNode)
;;                     a + b — all entries from both
;;   $intersect  : (ref $SetNode), (ref $SetNode) -> (ref $SetNode)
;;                     a & b — entries in both
;;   $difference : (ref $SetNode), (ref $SetNode) -> (ref $SetNode)
;;                     a - b — entries in a not in b
;;   $sym_diff   : (ref $SetNode), (ref $SetNode) -> (ref $SetNode)
;;                     a ^ b — entries in one but not both
;;   $subset     : (ref $SetNode), (ref $SetNode) -> i32
;;                     a <= b — 1 if every element of a is in b (short-circuits)
;;   $disjoint   : (ref $SetNode), (ref $SetNode) -> i32
;;                     a >< b — 1 if no common elements (short-circuits)
;;   $eq         : (ref $SetNode), (ref $SetNode) -> i32
;;                     a == b — same size and a <= b

(module

  ;; Type imports
  (import "rt/apply.wat"     "Closure"  (type $Closure  (sub any)))
  (import "rt/apply.wat"     "Captures" (type $Captures (sub any)))
  (import "rt/apply.wat"     "Fn3"      (type $Fn3      (sub any)))
  (import "rt/list.wat"     "List"     (type $List     (sub any)))
  (import "rt/num.wat"      "Num"      (type $Num      (sub any)))
  (import "rt/str.wat"      "Str"      (type $Str      (sub any)))
  ;; TODO: $ByteArray is currently a private type in std/str.wat; it's
  ;; used by fmt to write bytes directly. Either expose it via @pub or
  ;; move fmt's byte-buffer construction behind a public str helper.
  (import "rt/str.wat"      "ByteArray" (type $ByteArray (sub any)))

  ;; Func imports
  (import "rt/hashing.wat"  "hash_i31"
    (func $hash_i31 (param $key (ref eq)) (result i32)))
  (import "rt/protocols.wat" "deep_eq"
    (func $deep_eq (param $a (ref eq)) (param $b (ref eq)) (result i32)))
  (import "rt/apply.wat" "apply_0" (func $apply_0 (;apply-ctx;) (param (ref null any)) (param $cont (ref null any))))
  (import "rt/apply.wat" "apply_1" (func $apply_1 (;apply-ctx;) (param (ref null any)) (param $val (ref null any)) (param $cont (ref null any))))
  (import "rt/apply.wat" "apply_2_vals" (func $apply_2_vals (;apply-ctx;) (param (ref null any)) (param $a (ref null any)) (param $b (ref null any)) (param $cont (ref null any))))
  (import "rt/list.wat"     "head_any"
    (func $list_head_any (param $list (ref null any)) (result (ref null any))))
  (import "rt/list.wat"     "tail_any"
    (func $list_tail_any (param $list (ref null any)) (result (ref null any))))
  (import "rt/list.wat"     "is_empty"
    (func $list_is_empty (param (ref $List)) (result i32)))
  (import "rt/str.wat"      "_str_copy_to"
    (func $str_copy_to (param $dst (ref $ByteArray)) (param $pos i32) (param $src (ref $Str)) (result i32)))
  ;; repr_val — element formatter (per-type repr protocol dispatcher).
  (import "rt/repr.wat" "repr_val"
    (func $repr_val (param $val (ref any)) (result (ref $Str))))
  (import "rt/str.wat"      "_str_len"
    (func $str_len (param $str (ref $Str)) (result i32)))
  (import "rt/str.wat"      "StrBytesImpl" (type $StrBytesImpl (sub $Str)))
  ;; `set` is reified as a first-class $Type (like str/int/float), but unlike them
  ;; it carries a value-constructor: its `$new` is `$_set_apply`, which folds the
  ;; call args into a native $Set. So `set` both guards (`match s: set ..`) and
  ;; constructs (`set 1, 2`) under one name. new_unit_type mints it (with the
  ;; default tuple ctor); type_set_ctor overwrites `$new` with the set ctor.
  ;; `$Type` stays opaque here -- its layout is private to types.wat.
  (import "rt/types.wat" "Type" (type $Type (sub any)))
  (import "rt/types.wat" "new_unit_type"
    (func $new_unit_type (param (ref i31)) (result (ref $Type))))
  (import "rt/types.wat" "type_set_ctor"
    (func $type_set_ctor (param (ref null any)) (param (ref null any)) (result (ref null any))))
  (import "rt/apply.wat" "Closure" (type $Closure (sub (struct
    (field $func funcref)
    (field $captures (ref null $Captures))))))
  (import "rt/apply.wat" "Captures" (type $Captures (array (mut (ref null any)))))


  ;; -- $Set type ------------------------------------------------------------
  ;;
  ;; Opaque public type. Subtype $SetImpl carries the actual fields.

  (type $Set (@pub) (sub (struct)))


  ;; -- Type definitions -----------------------------------------------

  ;; Internal set types. Implementation details — user code sees $Set
  ;; via the $SetImpl wrapper below.

  ;; $SetEntry — a single key.
  (type $SetEntry (struct
    (field $key (ref eq))
  ))

  ;; $SetChildren — dense array of struct refs.
  (type $SetChildren (array (mut (ref null struct))))

  (rec
    ;; $SetNode — bitmap + dense children array.
    (type $SetNode (struct
      (field $bitmap (mut i32))
      (field $children (ref $SetChildren))
    ))

    ;; $SetCollision — flat array of entries sharing the same hash.
    (type $SetCollision (struct
      (field $col_hash i32)
      (field $col_entries (ref $SetChildren))
    ))

    ;; $SetImpl — wraps $SetNode as a $Set.
    (type $SetImpl (sub $Set (struct
      (field $node (ref $SetNode))
    )))
  )


  ;; -- Helpers --------------------------------------------------------

  (func $_set_hash_fragment (param $hash i32) (param $depth i32) (result i32)
    local.get $hash
    local.get $depth
    i32.const 5
    i32.mul
    i32.shr_u
    i32.const 0x1f
    i32.and
  )

  (func $_set_bit_index (param $bitmap i32) (param $fragment i32) (result i32)
    local.get $bitmap
    i32.const 1
    local.get $fragment
    i32.shl
    i32.const 1
    i32.sub
    i32.and
    i32.popcnt
  )

  (func $_set_collision_find
    (param $entries (ref $SetChildren))
    (param $key (ref eq))
    (result i32)

    (local $i i32)
    (local $len i32)
    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $not_found
      (loop $scan
        (br_if $not_found
          (i32.ge_u (local.get $i) (local.get $len)))
        (if (call $deep_eq
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry)
                  (array.get $SetChildren
                    (local.get $entries)
                    (local.get $i))))
              (local.get $key))
          (then (return (local.get $i))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $scan)))
    (i32.const -1)
  )


  ;; -- Empty ----------------------------------------------------------

  (global $empty_node (ref $SetNode)
    (struct.new $SetNode
      (i32.const 0)
      (array.new_fixed $SetChildren 0)
    )
  )

  (func $new (@pub) (result (ref $SetNode))
    global.get $empty_node
  )


  ;; -- Has ------------------------------------------------------------

  (func $has (@pub)
    (param $current (ref $SetNode))
    (param $key (ref eq))
    (result i32)

    (local $h i32)
    (local $depth i32)
    (local $fragment i32)
    (local $bit i32)
    (local $bitmap i32)
    (local $idx i32)
    (local $child (ref null struct))

    (local.set $h (call $hash_i31(local.get $key)))
    (local.set $depth (i32.const 0))

    (block $not_found
      (loop $descend
        (local.set $fragment
          (call $_set_hash_fragment (local.get $h) (local.get $depth)))
        (local.set $bitmap
          (struct.get $SetNode $bitmap (local.get $current)))
        (local.set $bit
          (i32.shl (i32.const 1) (local.get $fragment)))

        (br_if $not_found
          (i32.eqz (i32.and (local.get $bitmap) (local.get $bit))))

        (local.set $idx
          (call $_set_bit_index (local.get $bitmap) (local.get $fragment)))
        (local.set $child
          (array.get $SetChildren
            (struct.get $SetNode $children (local.get $current))
            (local.get $idx)))

        ;; entry — check key
        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (if (call $deep_eq
                  (struct.get $SetEntry $key
                    (ref.cast (ref $SetEntry) (local.get $child)))
                  (local.get $key))
              (then (return (i32.const 1)))
              (else (br $not_found)))))

        ;; collision — scan
        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (return
              (i32.ge_s
                (call $_set_collision_find
                  (struct.get $SetCollision $col_entries
                    (ref.cast (ref $SetCollision) (local.get $child)))
                  (local.get $key))
                (i32.const 0)))))

        ;; sub-node
        (local.set $current
          (ref.cast (ref $SetNode) (local.get $child)))
        (local.set $depth
          (i32.add (local.get $depth) (i32.const 1)))
        (br $descend)))

    (i32.const 0)
  )


  ;; -- Add ------------------------------------------------------------

  (func $set
    (param $current (ref $SetNode))
    (param $key (ref eq))
    (result (ref $SetNode))

    (call $_set_set_inner
      (local.get $current)
      (local.get $key)
      (call $hash_i31(local.get $key))
      (i32.const 0))
  )

  (func $_set_set_inner
    (param $current (ref $SetNode))
    (param $key (ref eq))
    (param $h i32)
    (param $depth i32)
    (result (ref $SetNode))

    (local $fragment i32)
    (local $bit i32)
    (local $bitmap i32)
    (local $idx i32)
    (local $old_children (ref $SetChildren))
    (local $new_children (ref $SetChildren))
    (local $old_len i32)
    (local $child (ref null struct))
    (local $new_entry (ref $SetEntry))
    (local $i i32)
    (local $col_entries (ref $SetChildren))
    (local $col_idx i32)
    (local $new_col_entries (ref $SetChildren))

    (local.set $fragment
      (call $_set_hash_fragment (local.get $h) (local.get $depth)))
    (local.set $bit
      (i32.shl (i32.const 1) (local.get $fragment)))
    (local.set $bitmap
      (struct.get $SetNode $bitmap (local.get $current)))
    (local.set $idx
      (call $_set_bit_index (local.get $bitmap) (local.get $fragment)))
    (local.set $old_children
      (struct.get $SetNode $children (local.get $current)))
    (local.set $old_len
      (array.len (local.get $old_children)))

    (local.set $new_entry
      (struct.new $SetEntry (local.get $key)))

    ;; bit not set — insert new entry at idx
    (if (i32.eqz (i32.and (local.get $bitmap) (local.get $bit)))
      (then
        (local.set $new_children
          (array.new $SetChildren
            (local.get $new_entry)
            (i32.add (local.get $old_len) (i32.const 1))))

        (local.set $i (i32.const 0))
        (block $done_before
          (loop $copy_before
            (br_if $done_before
              (i32.ge_u (local.get $i) (local.get $idx)))
            (array.set $SetChildren
              (local.get $new_children)
              (local.get $i)
              (array.get $SetChildren
                (local.get $old_children)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_before)))

        (local.set $i (local.get $idx))
        (block $done_after
          (loop $copy_after
            (br_if $done_after
              (i32.ge_u (local.get $i) (local.get $old_len)))
            (array.set $SetChildren
              (local.get $new_children)
              (i32.add (local.get $i) (i32.const 1))
              (array.get $SetChildren
                (local.get $old_children)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_after)))

        (array.set $SetChildren
          (local.get $new_children)
          (local.get $idx)
          (local.get $new_entry))

        (return
          (struct.new $SetNode
            (i32.or (local.get $bitmap) (local.get $bit))
            (local.get $new_children)))))

    ;; bit is set — slot exists
    (local.set $child
      (array.get $SetChildren
        (local.get $old_children)
        (local.get $idx)))

    ;; collision node
    (if (ref.test (ref $SetCollision) (local.get $child))
      (then
        (local.set $col_entries
          (struct.get $SetCollision $col_entries
            (ref.cast (ref $SetCollision) (local.get $child))))
        (local.set $col_idx
          (call $_set_collision_find (local.get $col_entries) (local.get $key)))

        ;; already present — return unchanged
        (if (i32.ge_s (local.get $col_idx) (i32.const 0))
          (then (return (local.get $current))))

        ;; append new entry to collision
        (local.set $new_col_entries
          (array.new $SetChildren
            (local.get $new_entry)
            (i32.add (array.len (local.get $col_entries)) (i32.const 1))))
        (array.copy $SetChildren $SetChildren
          (local.get $new_col_entries) (i32.const 0)
          (local.get $col_entries) (i32.const 0)
          (array.len (local.get $col_entries)))

        (local.set $new_children
          (array.new $SetChildren
            (local.get $new_entry)
            (local.get $old_len)))
        (array.copy $SetChildren $SetChildren
          (local.get $new_children) (i32.const 0)
          (local.get $old_children) (i32.const 0)
          (local.get $old_len))
        (array.set $SetChildren
          (local.get $new_children)
          (local.get $idx)
          (struct.new $SetCollision
            (struct.get $SetCollision $col_hash
              (ref.cast (ref $SetCollision) (local.get $child)))
            (local.get $new_col_entries)))
        (return
          (struct.new $SetNode
            (local.get $bitmap)
            (local.get $new_children)))))

    ;; entry
    (if (ref.test (ref $SetEntry) (local.get $child))
      (then
        ;; same key — already present, return unchanged
        (if (call $deep_eq
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry) (local.get $child)))
              (local.get $key))
          (then (return (local.get $current)))
          (else
            ;; different key — push deeper or create collision
            (if (i32.ge_u (local.get $depth) (i32.const 6))
              (then
                ;; max depth — collision node
                (local.set $new_children
                  (array.new $SetChildren
                    (local.get $new_entry)
                    (local.get $old_len)))
                (array.copy $SetChildren $SetChildren
                  (local.get $new_children) (i32.const 0)
                  (local.get $old_children) (i32.const 0)
                  (local.get $old_len))
                (array.set $SetChildren
                  (local.get $new_children)
                  (local.get $idx)
                  (struct.new $SetCollision
                    (local.get $h)
                    (array.new_fixed $SetChildren 2
                      (local.get $child)
                      (local.get $new_entry))))
                (return
                  (struct.new $SetNode
                    (local.get $bitmap)
                    (local.get $new_children))))
              (else
                ;; push both into sub-node
                (local.set $new_children
                  (array.new $SetChildren
                    (local.get $new_entry)
                    (local.get $old_len)))
                (array.copy $SetChildren $SetChildren
                  (local.get $new_children) (i32.const 0)
                  (local.get $old_children) (i32.const 0)
                  (local.get $old_len))
                (array.set $SetChildren
                  (local.get $new_children)
                  (local.get $idx)
                  (call $_set_set_inner
                    (call $_set_set_inner
                      (call $new)
                      (struct.get $SetEntry $key
                        (ref.cast (ref $SetEntry) (local.get $child)))
                      (call $hash_i31
                        (struct.get $SetEntry $key
                          (ref.cast (ref $SetEntry) (local.get $child))))
                      (i32.add (local.get $depth) (i32.const 1)))
                    (local.get $key)
                    (local.get $h)
                    (i32.add (local.get $depth) (i32.const 1))))
                (return
                  (struct.new $SetNode
                    (local.get $bitmap)
                    (local.get $new_children)))))))))

    ;; sub-node — recurse
    (local.set $new_children
      (array.new $SetChildren
        (local.get $new_entry)
        (local.get $old_len)))
    (array.copy $SetChildren $SetChildren
      (local.get $new_children) (i32.const 0)
      (local.get $old_children) (i32.const 0)
      (local.get $old_len))
    (array.set $SetChildren
      (local.get $new_children)
      (local.get $idx)
      (call $_set_set_inner
        (ref.cast (ref $SetNode) (local.get $child))
        (local.get $key)
        (local.get $h)
        (i32.add (local.get $depth) (i32.const 1))))
    (struct.new $SetNode
      (local.get $bitmap)
      (local.get $new_children))
  )


  ;; -- Remove ---------------------------------------------------------

  (func $remove (@pub)
    (param $current (ref $SetNode))
    (param $key (ref eq))
    (result (ref $SetNode))

    (call $_set_remove_inner
      (local.get $current)
      (local.get $key)
      (call $hash_i31(local.get $key))
      (i32.const 0))
  )

  (func $_set_remove_inner
    (param $current (ref $SetNode))
    (param $key (ref eq))
    (param $h i32)
    (param $depth i32)
    (result (ref $SetNode))

    (local $fragment i32)
    (local $bit i32)
    (local $bitmap i32)
    (local $idx i32)
    (local $old_children (ref $SetChildren))
    (local $new_children (ref $SetChildren))
    (local $old_len i32)
    (local $child (ref null struct))
    (local $sub_result (ref $SetNode))
    (local $i i32)
    (local $col_entries (ref $SetChildren))
    (local $col_idx i32)
    (local $col_len i32)
    (local $new_col_entries (ref $SetChildren))

    (local.set $fragment
      (call $_set_hash_fragment (local.get $h) (local.get $depth)))
    (local.set $bit
      (i32.shl (i32.const 1) (local.get $fragment)))
    (local.set $bitmap
      (struct.get $SetNode $bitmap (local.get $current)))
    (local.set $old_children
      (struct.get $SetNode $children (local.get $current)))
    (local.set $old_len
      (array.len (local.get $old_children)))

    ;; bit not set — absent
    (if (i32.eqz (i32.and (local.get $bitmap) (local.get $bit)))
      (then (return (local.get $current))))

    (local.set $idx
      (call $_set_bit_index (local.get $bitmap) (local.get $fragment)))
    (local.set $child
      (array.get $SetChildren
        (local.get $old_children)
        (local.get $idx)))

    ;; collision node
    (if (ref.test (ref $SetCollision) (local.get $child))
      (then
        (local.set $col_entries
          (struct.get $SetCollision $col_entries
            (ref.cast (ref $SetCollision) (local.get $child))))
        (local.set $col_len
          (array.len (local.get $col_entries)))
        (local.set $col_idx
          (call $_set_collision_find (local.get $col_entries) (local.get $key)))

        (if (i32.lt_s (local.get $col_idx) (i32.const 0))
          (then (return (local.get $current))))

        ;; 2 entries — collapse to single entry
        (if (i32.eq (local.get $col_len) (i32.const 2))
          (then
            (local.set $new_children
              (array.new $SetChildren
                (array.get $SetChildren
                  (local.get $col_entries)
                  (if (result i32)
                    (i32.eq (local.get $col_idx) (i32.const 0))
                    (then (i32.const 1))
                    (else (i32.const 0))))
                (local.get $old_len)))
            (array.copy $SetChildren $SetChildren
              (local.get $new_children) (i32.const 0)
              (local.get $old_children) (i32.const 0)
              (local.get $old_len))
            (array.set $SetChildren
              (local.get $new_children)
              (local.get $idx)
              (array.get $SetChildren
                (local.get $col_entries)
                (if (result i32)
                  (i32.eq (local.get $col_idx) (i32.const 0))
                  (then (i32.const 1))
                  (else (i32.const 0)))))
            (return
              (struct.new $SetNode
                (local.get $bitmap)
                (local.get $new_children)))))

        ;; 3+ entries — shrink collision
        (local.set $new_col_entries
          (array.new $SetChildren
            (array.get $SetChildren
              (local.get $col_entries)
              (if (result i32)
                (i32.eq (local.get $col_idx) (i32.const 0))
                (then (i32.const 1))
                (else (i32.const 0))))
            (i32.sub (local.get $col_len) (i32.const 1))))

        (local.set $i (i32.const 0))
        (block $done_before
          (loop $copy_before
            (br_if $done_before
              (i32.ge_u (local.get $i) (local.get $col_idx)))
            (array.set $SetChildren
              (local.get $new_col_entries)
              (local.get $i)
              (array.get $SetChildren
                (local.get $col_entries)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_before)))

        (local.set $i (i32.add (local.get $col_idx) (i32.const 1)))
        (block $done_after
          (loop $copy_after
            (br_if $done_after
              (i32.ge_u (local.get $i) (local.get $col_len)))
            (array.set $SetChildren
              (local.get $new_col_entries)
              (i32.sub (local.get $i) (i32.const 1))
              (array.get $SetChildren
                (local.get $col_entries)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_after)))

        (local.set $new_children
          (array.new $SetChildren
            (local.get $child)
            (local.get $old_len)))
        (array.copy $SetChildren $SetChildren
          (local.get $new_children) (i32.const 0)
          (local.get $old_children) (i32.const 0)
          (local.get $old_len))
        (array.set $SetChildren
          (local.get $new_children)
          (local.get $idx)
          (struct.new $SetCollision
            (struct.get $SetCollision $col_hash
              (ref.cast (ref $SetCollision) (local.get $child)))
            (local.get $new_col_entries)))
        (return
          (struct.new $SetNode
            (local.get $bitmap)
            (local.get $new_children)))))

    ;; entry
    (if (ref.test (ref $SetEntry) (local.get $child))
      (then
        (if (i32.eqz
              (ref.eq
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry) (local.get $child)))
                (local.get $key)))
          (then (return (local.get $current))))

        (if (i32.eq (local.get $old_len) (i32.const 1))
          (then (return (call $new))))

        (local.set $new_children
          (array.new $SetChildren
            (array.get $SetChildren
              (local.get $old_children)
              (if (result i32)
                (i32.eq (local.get $idx) (i32.const 0))
                (then (i32.const 1))
                (else (i32.const 0))))
            (i32.sub (local.get $old_len) (i32.const 1))))

        (local.set $i (i32.const 0))
        (block $done_before
          (loop $copy_before
            (br_if $done_before
              (i32.ge_u (local.get $i) (local.get $idx)))
            (array.set $SetChildren
              (local.get $new_children)
              (local.get $i)
              (array.get $SetChildren
                (local.get $old_children)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_before)))

        (local.set $i (i32.add (local.get $idx) (i32.const 1)))
        (block $done_after
          (loop $copy_after
            (br_if $done_after
              (i32.ge_u (local.get $i) (local.get $old_len)))
            (array.set $SetChildren
              (local.get $new_children)
              (i32.sub (local.get $i) (i32.const 1))
              (array.get $SetChildren
                (local.get $old_children)
                (local.get $i)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $copy_after)))

        (return
          (struct.new $SetNode
            (i32.xor (local.get $bitmap) (local.get $bit))
            (local.get $new_children)))))

    ;; sub-node — recurse
    (local.set $sub_result
      (call $_set_remove_inner
        (ref.cast (ref $SetNode) (local.get $child))
        (local.get $key)
        (local.get $h)
        (i32.add (local.get $depth) (i32.const 1))))

    (if (ref.eq (local.get $sub_result)
                (ref.cast (ref $SetNode) (local.get $child)))
      (then (return (local.get $current))))

    (local.set $new_children
      (array.new $SetChildren
        (local.get $sub_result)
        (local.get $old_len)))
    (array.copy $SetChildren $SetChildren
      (local.get $new_children) (i32.const 0)
      (local.get $old_children) (i32.const 0)
      (local.get $old_len))
    (array.set $SetChildren
      (local.get $new_children)
      (local.get $idx)
      (local.get $sub_result))
    (struct.new $SetNode
      (local.get $bitmap)
      (local.get $new_children))
  )


  ;; -- Size -----------------------------------------------------------

  (func $size (@pub)
    (param $node (ref $SetNode))
    (result i32)

    (call $_set_size_node (local.get $node))
  )

  (func $_set_size_node
    (param $node (ref $SetNode))
    (result i32)

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $count i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $node)))
    (local.set $len (array.len (local.get $children)))
    (local.set $count (i32.const 0))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (local.set $count (i32.add (local.get $count) (i32.const 1)))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $count
              (i32.add (local.get $count)
                (call $_set_size_node
                  (ref.cast (ref $SetNode) (local.get $child)))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $count
              (i32.add (local.get $count)
                (array.len
                  (struct.get $SetCollision $col_entries
                    (ref.cast (ref $SetCollision) (local.get $child))))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $count)
  )


  ;; -- Union ----------------------------------------------------------

  ;; a + b — all entries from both.
  (func $union (@pub)
    (param $dest (ref $SetNode))
    (param $src (ref $SetNode))
    (result (ref $SetNode))

    (call $_set_union_node (local.get $dest) (local.get $src))
  )

  (func $_set_union_node
    (param $dest (ref $SetNode))
    (param $src (ref $SetNode))
    (result (ref $SetNode))

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $src)))
    (local.set $len (array.len (local.get $children)))

    (if (i32.eqz (local.get $len))
      (then (return (local.get $dest))))

    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (local.set $dest
              (call $set (local.get $dest)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry) (local.get $child)))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $dest
              (call $_set_union_node (local.get $dest)
                (ref.cast (ref $SetNode) (local.get $child))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $dest
              (call $_set_union_collision (local.get $dest)
                (struct.get $SetCollision $col_entries
                  (ref.cast (ref $SetCollision) (local.get $child)))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $dest)
  )

  (func $_set_union_collision
    (param $dest (ref $SetNode))
    (param $entries (ref $SetChildren))
    (result (ref $SetNode))

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $dest
          (call $set (local.get $dest)
            (struct.get $SetEntry $key
              (ref.cast (ref $SetEntry)
                (array.get $SetChildren
                  (local.get $entries)
                  (local.get $i))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $dest)
  )


  ;; -- Intersection ---------------------------------------------------

  ;; a & b — entries in both.
  ;; Walks a, keeps entries that are also in b.
  (func $intersect (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result (ref $SetNode))

    (call $_set_intersect_node
      (call $new)
      (local.get $a)
      (local.get $b))
  )

  (func $_set_intersect_node
    (param $result (ref $SetNode))
    (param $src (ref $SetNode))
    (param $other (ref $SetNode))
    (result (ref $SetNode))

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $src)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (if (call $has (local.get $other)
                  (struct.get $SetEntry $key
                    (ref.cast (ref $SetEntry) (local.get $child))))
              (then
                (local.set $result
                  (call $set (local.get $result)
                    (struct.get $SetEntry $key
                      (ref.cast (ref $SetEntry) (local.get $child)))))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $result
              (call $_set_intersect_node
                (local.get $result)
                (ref.cast (ref $SetNode) (local.get $child))
                (local.get $other)))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $result
              (call $_set_intersect_collision
                (local.get $result)
                (struct.get $SetCollision $col_entries
                  (ref.cast (ref $SetCollision) (local.get $child)))
                (local.get $other)))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $result)
  )

  (func $_set_intersect_collision
    (param $result (ref $SetNode))
    (param $entries (ref $SetChildren))
    (param $other (ref $SetNode))
    (result (ref $SetNode))

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (if (call $has (local.get $other)
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry)
                  (array.get $SetChildren
                    (local.get $entries)
                    (local.get $i)))))
          (then
            (local.set $result
              (call $set (local.get $result)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry)
                    (array.get $SetChildren
                      (local.get $entries)
                      (local.get $i))))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $result)
  )


  ;; -- Difference -----------------------------------------------------

  ;; a - b — entries in a not in b.
  (func $difference (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result (ref $SetNode))

    (call $_set_difference_node
      (call $new)
      (local.get $a)
      (local.get $b))
  )

  (func $_set_difference_node
    (param $result (ref $SetNode))
    (param $src (ref $SetNode))
    (param $other (ref $SetNode))
    (result (ref $SetNode))

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $src)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (if (i32.eqz
                  (call $has (local.get $other)
                    (struct.get $SetEntry $key
                      (ref.cast (ref $SetEntry) (local.get $child)))))
              (then
                (local.set $result
                  (call $set (local.get $result)
                    (struct.get $SetEntry $key
                      (ref.cast (ref $SetEntry) (local.get $child)))))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $result
              (call $_set_difference_node
                (local.get $result)
                (ref.cast (ref $SetNode) (local.get $child))
                (local.get $other)))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $result
              (call $_set_difference_collision
                (local.get $result)
                (struct.get $SetCollision $col_entries
                  (ref.cast (ref $SetCollision) (local.get $child)))
                (local.get $other)))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $result)
  )

  (func $_set_difference_collision
    (param $result (ref $SetNode))
    (param $entries (ref $SetChildren))
    (param $other (ref $SetNode))
    (result (ref $SetNode))

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (if (i32.eqz
              (call $has (local.get $other)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry)
                    (array.get $SetChildren
                      (local.get $entries)
                      (local.get $i))))))
          (then
            (local.set $result
              (call $set (local.get $result)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry)
                    (array.get $SetChildren
                      (local.get $entries)
                      (local.get $i))))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $result)
  )


  ;; -- Symmetric difference -------------------------------------------

  ;; a ^ b — entries in one but not both.
  ;; Thin wrapper: union(difference(a, b), difference(b, a))
  (func $sym_diff (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result (ref $SetNode))

    (call $union
      (call $difference (local.get $a) (local.get $b))
      (call $difference (local.get $b) (local.get $a)))
  )


  ;; -- Subset ---------------------------------------------------------

  ;; a <= b — 1 if every element of a is in b.
  ;; Short-circuits on first element of a not found in b.
  (func $subset (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result i32)

    (call $_set_subset_node (local.get $a) (local.get $b))
  )

  ;; Returns 1 if all entries in src are in other, 0 on first miss.
  (func $_set_subset_node
    (param $src (ref $SetNode))
    (param $other (ref $SetNode))
    (result i32)

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $src)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (if (i32.eqz
                  (call $has (local.get $other)
                    (struct.get $SetEntry $key
                      (ref.cast (ref $SetEntry) (local.get $child)))))
              (then (return (i32.const 0))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (if (i32.eqz
                  (call $_set_subset_node
                    (ref.cast (ref $SetNode) (local.get $child))
                    (local.get $other)))
              (then (return (i32.const 0))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (if (i32.eqz
                  (call $_set_subset_collision
                    (struct.get $SetCollision $col_entries
                      (ref.cast (ref $SetCollision) (local.get $child)))
                    (local.get $other)))
              (then (return (i32.const 0))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (i32.const 1)
  )

  (func $_set_subset_collision
    (param $entries (ref $SetChildren))
    (param $other (ref $SetNode))
    (result i32)

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (if (i32.eqz
              (call $has (local.get $other)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry)
                    (array.get $SetChildren
                      (local.get $entries)
                      (local.get $i))))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (i32.const 1)
  )


  ;; -- Disjoint -------------------------------------------------------

  ;; a >< b — 1 if no common elements.
  ;; Short-circuits on first element of a found in b.
  (func $disjoint (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result i32)

    (call $_set_disjoint_node (local.get $a) (local.get $b))
  )

  ;; Returns 1 if no entry in src is in other, 0 on first hit.
  (func $_set_disjoint_node
    (param $src (ref $SetNode))
    (param $other (ref $SetNode))
    (result i32)

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $src)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (if (call $has (local.get $other)
                  (struct.get $SetEntry $key
                    (ref.cast (ref $SetEntry) (local.get $child))))
              (then (return (i32.const 0))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (if (i32.eqz
                  (call $_set_disjoint_node
                    (ref.cast (ref $SetNode) (local.get $child))
                    (local.get $other)))
              (then (return (i32.const 0))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (if (i32.eqz
                  (call $_set_disjoint_collision
                    (struct.get $SetCollision $col_entries
                      (ref.cast (ref $SetCollision) (local.get $child)))
                    (local.get $other)))
              (then (return (i32.const 0))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (i32.const 1)
  )

  (func $_set_disjoint_collision
    (param $entries (ref $SetChildren))
    (param $other (ref $SetNode))
    (result i32)

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))
    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (if (call $has (local.get $other)
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry)
                  (array.get $SetChildren
                    (local.get $entries)
                    (local.get $i)))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (i32.const 1)
  )


  ;; -- Equality -------------------------------------------------------

  ;; a == b — same size and a is subset of b.
  (func $eq (@pub)
    (param $a (ref $SetNode))
    (param $b (ref $SetNode))
    (result i32)

    (if (i32.ne
          (call $size (local.get $a))
          (call $size (local.get $b)))
      (then (return (i32.const 0))))

    (call $subset (local.get $a) (local.get $b))
  )


  ;; -- Set wrappers (user-visible API) -----------------------------------
  ;; Wrap/unwrap $SetImpl ↔ $SetNode at the boundary.

  ;; Public surface: all wrappers below take/return (ref $Set). The
  ;; $SetImpl wrapper is purely internal — never appears in any export
  ;; signature. Each wrapper does an internal cast to $SetImpl.

  (func $impl_empty (@pub) (result (ref $Set))
    (struct.new $SetImpl (global.get $empty_node))
  )

  (func $impl_has (@pub)
    (param $s (ref $Set)) (param $key (ref eq))
    (result i32)
    (call $has
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s)))
      (local.get $key))
  )

  ;; op_in : (s, key) → 1 if key is in s, else 0.
  (func $op_in (@impl "std/operators.fnk:op_in" _ $Set)
    (param $s (ref $Set)) (param $key (ref eq))
    (result i32)
    (call $has
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s)))
      (local.get $key))
  )

  (func $op_notin (@impl "std/operators.fnk:op_notin" _ $Set)
    (param $s (ref $Set)) (param $key (ref eq))
    (result i32)
    (i32.eqz (call $op_in (local.get $s) (local.get $key)))
  )

  (func $impl_set (@pub)
    (param $s (ref $Set)) (param $key (ref eq))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $set
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s)))
        (local.get $key)))
  )

  (func $impl_remove (@pub)
    (param $s (ref $Set)) (param $key (ref eq))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $remove
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s)))
        (local.get $key)))
  )

  (func $impl_size (@pub)
    (param $s (ref $Set)) (result i32)
    (call $size
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s))))
  )

  (func $op_plus (@impl "std/operators.fnk:op_plus" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $union
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b)))))
  )

  ;; or — alias for union (same semantics as +).
  (func $op_or (@impl "std/operators.fnk:op_or" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result (ref $Set))
    (return_call $op_plus (local.get $a) (local.get $b))
  )

  (func $op_and (@impl "std/operators.fnk:op_and" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $intersect
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b)))))
  )

  (func $op_minus (@impl "std/operators.fnk:op_minus" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $difference
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b)))))
  )

  (func $op_xor (@impl "std/operators.fnk:op_xor" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result (ref $Set))
    (struct.new $SetImpl
      (call $sym_diff
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b)))))
  )

  (func $op_lte (@impl "std/operators.fnk:op_lte" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (call $subset
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b))))
  )

  (func $op_gte (@impl "std/operators.fnk:op_gte" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (call $subset
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b)))
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a))))
  )

  ;; Strict subset: a <= b AND |a| != |b|.
  (func $op_lt (@impl "std/operators.fnk:op_lt" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (local $a_node (ref $SetNode))
    (local $b_node (ref $SetNode))
    (local.set $a_node (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a))))
    (local.set $b_node (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b))))
    (i32.and
      (call $subset (local.get $a_node) (local.get $b_node))
      (i32.ne
        (call $_set_size_node (local.get $a_node))
        (call $_set_size_node (local.get $b_node))))
  )

  ;; Strict superset: a >= b AND |a| != |b|.
  (func $op_gt (@impl "std/operators.fnk:op_gt" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (local $a_node (ref $SetNode))
    (local $b_node (ref $SetNode))
    (local.set $a_node (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a))))
    (local.set $b_node (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b))))
    (i32.and
      (call $subset (local.get $b_node) (local.get $a_node))
      (i32.ne
        (call $_set_size_node (local.get $a_node))
        (call $_set_size_node (local.get $b_node))))
  )

  (func $op_disjoint (@impl "std/operators.fnk:op_disjoint" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (call $disjoint
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b))))
  )

  ;; Structural set equality (order-independent). Also reached via deep_eq's
  ;; $Set arm for sets nested in records/lists/sets.
  ;;
  ;; TODO: no content hash for sets yet -- hashing.wat has no $Set arm, so a
  ;; set can't be a HAMT key (it would hit (unreachable)). For sets as keys,
  ;; add a COMMUTATIVE content hash (order-independent, e.g. XOR of element
  ;; hashes) consistent with this equality -- same shape records will use,
  ;; the opposite of list's order-sensitive hash. Prefer lazy-memoized over
  ;; eager-on-write. See hashing.wat (the $Dict stub) for the shared design
  ;; note.
  (func $op_eq (@pub) (@impl "std/operators.fnk:op_eq" $Set $Set)
    (param $a (ref $Set)) (param $b (ref $Set))
    (result i32)
    (call $eq
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $a)))
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $b))))
  )

  ;; op_empty : (ref $Set) -> i32
  ;; True iff the set has no entries.
  (func $op_empty (@impl "std/operators.fnk:op_empty" $Set)
    (param $s (ref $Set)) (result i32)
    (i32.eqz
      (call $_set_size_node
        (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s)))))
  )

  ;; seq_pop(set, fail, succ) — peel one element off a set.
  ;; If empty: tail-call fail() with no args.
  ;; Else: tail-call succ(head, rest) where head is the picked key
  ;; and rest is a $Set without that key. HAMT walk order is
  ;; deterministic (hash-bucket), not insertion order, but stable
  ;; for a given set.
  (func $seq_pop (@impl "std/seq.fnk:pop" $Set)
    (param $ctx (ref null any))
    (param $s (ref null any)) (param $fail (ref null any)) (param $succ (ref null any))

    (local $node (ref $SetNode))
    (local $key (ref eq))
    (local $rest_node (ref $SetNode))

    (local.set $node
      (struct.get $SetImpl $node (ref.cast (ref $SetImpl) (local.get $s))))

    (if (i32.eqz (call $_set_size_node (local.get $node)))
      (then (return_call $apply_0
      (local.get $ctx) (local.get $fail))))

    (local.set $key (call $_pick_first_key (local.get $node)))
    (local.set $rest_node (call $remove (local.get $node) (local.get $key)))

    (return_call $apply_2_vals
      (local.get $ctx)
      (local.get $key)
      (struct.new $SetImpl (local.get $rest_node))
      (local.get $succ))
  )

  ;; _pick_first_key — walk HAMT and return the first key encountered
  ;; in iteration order. Used by seq_pop. Trap if empty (caller must
  ;; check size first).
  (func $_pick_first_key
    (param $node (ref $SetNode)) (result (ref eq))

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children (struct.get $SetNode $children (local.get $node)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))

        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (return
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry) (local.get $child))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (return
              (call $_pick_first_key
                (ref.cast (ref $SetNode) (local.get $child))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (return
              (struct.get $SetEntry $key
                (ref.cast (ref $SetEntry)
                  (array.get $SetChildren
                    (struct.get $SetCollision $col_entries
                      (ref.cast (ref $SetCollision) (local.get $child)))
                    (i32.const 0)))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (unreachable)
  )


  ;; -- Fmt --------------------------------------------------------------
  ;;
  ;; Render a $Set as a string: `set v1, v2, ...` with each element
  ;; formatted via repr.wat:repr_val. Empty set renders as `set _`.
  ;;
  ;; Two-pass byte-buffer build, mirroring the rec formatter in dict.wat.

  (func $fmt (@pub) (@impl "std/str.fnk:fmt" $Set) (param $set (ref $Set)) (result (ref $Str))

    (local $node (ref $SetNode))
    (local $entry_count i32)
    (local $total i32)
    (local $buf (ref $ByteArray))
    (local $pos i32)

    (local.set $node
      (struct.get $SetImpl $node
        (ref.cast (ref $SetImpl) (local.get $set))))

    (local.set $entry_count
      (call $_set_size_node (local.get $node)))

    ;; Empty: "set _"
    (if (i32.eqz (local.get $entry_count))
      (then
        (local.set $buf
          (array.new $ByteArray (i32.const 0) (i32.const 5)))
          (array.set $ByteArray (local.get $buf) (i32.const 0) (i32.const 0x73)) ;; 's'
          (array.set $ByteArray (local.get $buf) (i32.const 1) (i32.const 0x65)) ;; 'e'
          (array.set $ByteArray (local.get $buf) (i32.const 2) (i32.const 0x74)) ;; 't'
          (array.set $ByteArray (local.get $buf) (i32.const 3) (i32.const 0x20)) ;; ' '
          (array.set $ByteArray (local.get $buf) (i32.const 4) (i32.const 0x5F)) ;; '_'
          (return (struct.new $StrBytesImpl (local.get $buf)))))

    ;; Pass 1: total = "set " (4) + sum(value_len) + (count-1)*2 (", ").
    (local.set $total
      (i32.add
        (i32.const 4) ;; "set "
        (i32.add
          (call $_fmt_size_node (local.get $node))
          (i32.mul
            (i32.sub (local.get $entry_count) (i32.const 1))
            (i32.const 2)))))

    ;; Allocate.
    (local.set $buf
      (array.new $ByteArray (i32.const 0) (local.get $total)))

    ;; Write "set ".
    (array.set $ByteArray (local.get $buf) (i32.const 0) (i32.const 0x73)) ;; 's'
    (array.set $ByteArray (local.get $buf) (i32.const 1) (i32.const 0x65)) ;; 'e'
    (array.set $ByteArray (local.get $buf) (i32.const 2) (i32.const 0x74)) ;; 't'
    (array.set $ByteArray (local.get $buf) (i32.const 3) (i32.const 0x20)) ;; ' '
    (local.set $pos (i32.const 4))

    ;; Pass 2: copy entries.
    (local.set $pos
      (call $_fmt_copy_node
        (local.get $node) (local.get $buf) (local.get $pos)
        (i32.const 0))) ;; written = 0

    (struct.new $StrBytesImpl (local.get $buf))
  )

  ;; _fmt_size_node : (ref $SetNode) -> i32
  ;; Sum of formatted-value lengths across all entries (no separators).
  (func $_fmt_size_node
    (param $node (ref $SetNode))
    (result i32)

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $total i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $node)))
    (local.set $len (array.len (local.get $children)))
    (local.set $total (i32.const 0))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))

        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            (local.set $total
              (i32.add (local.get $total)
                (call $str_len
                  (call $repr_val
                    (ref.cast (ref any)
                      (struct.get $SetEntry $key
                        (ref.cast (ref $SetEntry) (local.get $child))))))))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $total
              (i32.add (local.get $total)
                (call $_fmt_size_node
                  (ref.cast (ref $SetNode) (local.get $child)))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $total
              (i32.add (local.get $total)
                (call $_fmt_size_collision
                  (struct.get $SetCollision $col_entries
                    (ref.cast (ref $SetCollision) (local.get $child))))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $total)
  )

  (func $_fmt_size_collision
    (param $entries (ref $SetChildren))
    (result i32)

    (local $len i32)
    (local $i i32)
    (local $total i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $total (i32.const 0))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $total
          (i32.add (local.get $total)
            (call $str_len
              (call $repr_val
                (ref.cast (ref any)
                  (struct.get $SetEntry $key
                    (ref.cast (ref $SetEntry)
                      (array.get $SetChildren (local.get $entries) (local.get $i)))))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $total)
  )

  ;; _fmt_copy_node : (node, buf, pos, written) -> new_pos
  ;; Copy formatted entries into buf. written counts entries already
  ;; emitted (used to decide whether to prepend ", ").
  (func $_fmt_copy_node
    (param $node (ref $SetNode))
    (param $buf (ref $ByteArray))
    (param $pos i32)
    (param $written i32)
    (result i32)

    (local $children (ref $SetChildren))
    (local $len i32)
    (local $i i32)
    (local $child (ref null struct))

    (local.set $children
      (struct.get $SetNode $children (local.get $node)))
    (local.set $len (array.len (local.get $children)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))

        (local.set $child
          (array.get $SetChildren (local.get $children) (local.get $i)))

        (if (ref.test (ref $SetEntry) (local.get $child))
          (then
            ;; Separator if not first.
            (if (local.get $written)
              (then
                (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x2C)) ;; ','
                (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
                (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x20)) ;; ' '
                (local.set $pos (i32.add (local.get $pos) (i32.const 1)))))

            (local.set $pos
              (call $str_copy_to
                (call $repr_val
                  (ref.cast (ref any)
                    (struct.get $SetEntry $key
                      (ref.cast (ref $SetEntry) (local.get $child)))))
                (local.get $buf)
                (local.get $pos)))
            (local.set $written (i32.add (local.get $written) (i32.const 1)))))

        (if (ref.test (ref $SetNode) (local.get $child))
          (then
            (local.set $pos
              (call $_fmt_copy_node
                (ref.cast (ref $SetNode) (local.get $child))
                (local.get $buf)
                (local.get $pos)
                (local.get $written)))
            (local.set $written
              (i32.add (local.get $written)
                (call $_set_size_node
                  (ref.cast (ref $SetNode) (local.get $child)))))))

        (if (ref.test (ref $SetCollision) (local.get $child))
          (then
            (local.set $pos
              (call $_fmt_copy_collision
                (struct.get $SetCollision $col_entries
                  (ref.cast (ref $SetCollision) (local.get $child)))
                (local.get $buf)
                (local.get $pos)
                (local.get $written)))
            (local.set $written
              (i32.add (local.get $written)
                (array.len
                  (struct.get $SetCollision $col_entries
                    (ref.cast (ref $SetCollision) (local.get $child))))))))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $pos)
  )

  (func $_fmt_copy_collision
    (param $entries (ref $SetChildren))
    (param $buf (ref $ByteArray))
    (param $pos i32)
    (param $written i32)
    (result i32)

    (local $len i32)
    (local $i i32)

    (local.set $len (array.len (local.get $entries)))
    (local.set $i (i32.const 0))

    (block $done
      (loop $walk
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))

        (if (local.get $written)
          (then
            (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x2C))
            (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
            (array.set $ByteArray (local.get $buf) (local.get $pos) (i32.const 0x20))
            (local.set $pos (i32.add (local.get $pos) (i32.const 1)))))

        (local.set $pos
          (call $str_copy_to
            (call $repr_val
              (ref.cast (ref any)
                (struct.get $SetEntry $key
                  (ref.cast (ref $SetEntry)
                    (array.get $SetChildren (local.get $entries) (local.get $i))))))
            (local.get $buf)
            (local.get $pos)))
        (local.set $written (i32.add (local.get $written) (i32.const 1)))

        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $walk)))

    (local.get $pos)
  )


  ;; -- $SetType value-constructor -------------------------------------------
  ;;
  ;; `$_set_apply` is $SetType's `$new`: applying `set` (a $Type) routes here via
  ;; type_apply -> apply_3. args = [cont, 1, 2, 3]. Peel cont off the head, fold
  ;; the remaining items into a $SetImpl, tail-call cont with the result. The
  ;; captures ([SetType]) are unused -- a set is a native value, not a tagged
  ;; $Inst, so it needs no type id.

  (elem declare func $_set_apply)

  (func $_set_apply (type $Fn3)
    (param $_caps (ref null any))
    (param $ctx (ref null any))
    (param $args (ref null any))

    (local $cursor (ref null any))
    (local $cont (ref null any))
    (local $node (ref $SetNode))
    (local $key (ref eq))

    ;; Peel cont off args[0].
    (local.set $cursor (local.get $args))
    (local.set $cont (call $list_head_any (local.get $cursor)))
    (local.set $cursor (call $list_tail_any (local.get $cursor)))

    ;; Start with empty SetNode.
    (local.set $node (call $new))

    ;; Walk remaining args, accumulating each key into the set.
    (block $done
      (loop $walk
        (br_if $done (call $list_is_empty (ref.cast (ref $List) (local.get $cursor))))
        (local.set $key
          (ref.cast (ref eq) (call $list_head_any (local.get $cursor))))
        (local.set $node
          (call $set (local.get $node) (local.get $key)))
        (local.set $cursor (call $list_tail_any (local.get $cursor)))
        (br $walk)))

    ;; Tail-call cont with [SetImpl(node)], threading caller's ctx.
    (return_call $apply_1
      (local.get $ctx)
      (struct.new $SetImpl (local.get $node))
      (local.get $cont))
  )

  ;; `$SetType` reifies `set` as its $Type singleton, with `$_set_apply` as its
  ;; value-constructor `$new`. new_unit_type gives it the default tuple ctor; we
  ;; overwrite that with a set-ctor closure. Registered once, before any user
  ;; code, by $register_set_type from the module (start) (rt/start.wat).
  ;;
  ;; NAME: the `set` reserved symbol. Baked as a literal here (the runtime never
  ;; runs resolve_symbols); MUST equal reserved_symbol_word("set") in
  ;; src/passes/wasm/link.rs: id 18 -> (18 << 3) | 0b010 = 146.
  (global $_set_type (mut (ref null $Type)) (ref.null none))

  ;; register_set_type() -- mint + register $SetType, attaching the set ctor to
  ;; its `$new`. Idempotent.
  (func $register_set_type (@pub)
    (local $t (ref $Type))
    (if (ref.is_null (global.get $_set_type))
      (then
        (local.set $t (call $new_unit_type (ref.i31 (i32.const 146))))
        (call $type_set_ctor (local.get $t)
          (struct.new $Closure
            (ref.func $_set_apply)
            (ref.null $Captures)))
        (drop)
        (global.set $_set_type (local.get $t)))))

  ;; set_new() -> the `set` intrinsic $Type singleton. Imported into std/set.fnk
  ;; as `set`. Registered by (start) before user code can call it.
  (func $set_new (@impl "std/set.fnk:set") (result (ref any))
    (ref.as_non_null (global.get $_set_type)))

  ;; SetType() -> the `set` singleton as a $Type. Imported into rt/types.wat for
  ;; the is_instance bridge (`ref.eq $SetType -> ref.test (ref $Set)`).
  (func $SetType (@pub) (result (ref $Type))
    (ref.as_non_null (global.get $_set_type)))

  ;; repr — same as fmt for sets (their fmt already calls repr on elements).
  (func $repr (@pub) (@impl "std/repr.fnk:repr" $Set)
    (param $set (ref $Set)) (result (ref $Str))
    (return_call $fmt (local.get $set)))

)
