//! The instructions. Each is one byte, followed by its operands: small numbers of variable
//! length, or four bytes for a place to jump to. In the comments the stack before and after
//! an instruction is written as `[a b] -> [c]`, with the top at the right.

macro_rules! ops {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u8)]
        enum Number { $($name),* }
        $($(#[$doc])* pub const $name: u8 = Number::$name as u8;)*
    };
}

ops! {
    POP, DUP,
    /// `[a b] -> [a b a b]`
    DUP2,
    /// `[a b c] -> [a b c a b c]`
    DUP3,
    SWAP,
    /// n: copies the value that has n values above it.
    PICK,
    /// n: puts a copy of the top below the n values under it.
    TUCK,
    /// n: removes n values below the top.
    NIP,
    UNDEF, NULL, TRUE, FALSE, EMPTY,
    /// zigzag number
    INT,
    /// constant
    CONST,

    // Variables
    GET_LOC, SET_LOC,
    /// variable, name: throws if it is not ready.
    GET_LOC_CHECK,
    /// variable, name: `[] -> []`, throws if it is not ready.
    CHECK_LOC,
    /// Makes a variable not ready again.
    CLEAR_LOC,
    /// Adds a small number to a variable: variable, zigzag number.
    ADD_LOC,
    /// depth, index
    GET_ENV, SET_ENV,
    /// depth, index, name
    GET_ENV_CHECK, CHECK_ENV,
    /// depth, index, name: a variable of another module.
    GET_IMPORT,
    /// name, cache
    GET_GLOBAL, SET_GLOBAL, TYPEOF_GLOBAL,
    /// name: gives a value to a global `let`.
    INIT_GLOBAL,
    /// name: throws because it is a constant.
    THROW_CONST,
    /// kind: throws an error of its own kind, see `throw_kind`.
    THROW_ERROR,
    /// n: a new set of n captured variables.
    PUSH_ENV,
    /// `[object] -> []`: the variables of a `with`.
    PUSH_WITH,
    /// A place for variables that `eval` adds.
    PUSH_VARS,
    POP_ENV,
    /// Replaces the innermost captured variables by a copy, for the next round of a loop.
    COPY_ENV,
    /// depth, name, jump: `[] -> [value]` and jumps if the object there has the name.
    WITH_GET,
    /// The same, `[] -> [function this]`.
    WITH_CALL,
    /// The same, `[] -> [object]`.
    WITH_REF,
    /// The same, deletes the name: `[] -> [bool]`.
    WITH_DELETE,
    /// name, jump: `[object] -> [object value]` and jumps, unless it is `EMPTY`.
    REF_GET,
    /// name, jump: `[object value] -> [value]` and jumps, or only drops the `EMPTY`.
    REF_SET,

    // Properties
    /// name, cache: `[object] -> [value]`
    GET_FIELD,
    /// cache: the property `length`.
    GET_LENGTH,
    /// name, cache: `[object] -> [value object]`
    GET_METHOD,
    /// name, cache: `[object value] -> [value]`
    SET_FIELD,
    /// `[object key] -> [value]`
    GET_INDEX,
    /// `[object key] -> [value object]`
    GET_INDEX_METHOD,
    /// `[object key value] -> [value]`
    SET_INDEX,
    /// `[object key] -> [object key]`: makes a property key, but first throws if the
    /// object is undefined or null.
    REQUIRE_KEY,
    /// `[object key] -> [bool]`
    DELETE,
    /// name: `[] -> [bool]`
    DELETE_GLOBAL,
    /// `[home key] -> [parent-of-home key]`: where `super.x` looks.
    SUPER_BASE,
    /// `[this parent key] -> [value]`
    GET_SUPER,
    /// `[this parent key value] -> [value]`
    SET_SUPER,
    /// Makes a property key of the top.
    TO_KEY,
    /// `[object symbol] -> [value]`
    GET_PRIVATE,
    /// `[object symbol value] -> [value]`
    SET_PRIVATE,
    /// `[symbol object] -> [bool]`
    IN_PRIVATE,
    /// constant: a new private name with this text.
    PRIVATE_NAME,

    // Building values
    NEW_OBJECT,
    /// n: `[a b c] -> [array]`
    NEW_ARRAY,
    /// `[array value] -> [array]`
    ARRAY_PUSH,
    ARRAY_HOLE,
    /// `[array iterable] -> [array]`
    ARRAY_SPREAD,
    /// name, cache: `[object value] -> [object]`
    DEF_FIELD,
    /// `[object key value] -> [object]`
    DEF_INDEX,
    /// kind: 0 method, 1 getter, 2 setter, plus 4 if it can be listed:
    /// `[object key function] -> [object]`
    DEF_METHOD,
    /// `[object key symbol] -> [object]`: a getter and a setter for a private field.
    DEF_ACCESSOR,
    /// `[object prototype] -> [object]`
    SET_PROTO,
    /// `[object source] -> [object]`
    COPY_PROPS,
    /// `[source array of keys] -> [object]`: all other properties.
    REST_OBJECT,
    /// function
    CLOSURE,
    /// `[key function] -> [key function]`: names the function after the key.
    NAME_FN,
    /// constant, constant
    REGEXP,
    /// template
    TEMPLATE,
    /// n: joins n values to one string.
    CONCAT,
    /// Throws if the top is undefined or null.
    REQUIRE_OBJECT,

    // Operators
    ADD, SUB, MUL, DIV, MOD, POW, SHL, SHR, USHR, AND, OR, XOR,
    LT, GT, LE, GE, EQ, NE, SEQ, SNE, INSTANCEOF, IN,
    NEG, PLUS, NOT, BIT_NOT, TYPEOF, INC, DEC, TO_NUMERIC,
    /// zigzag number: adds a small number to the top.
    ADD_INT,

    // Jumps
    JMP,
    /// Jump if false or true.
    JF, JT,
    /// Jump and keep the value, or drop it and go on.
    JF_KEEP, JT_KEEP,
    /// Jump and keep the value unless it is undefined or null.
    JVALUE_KEEP,
    /// Drop the value and jump if it is undefined or null.
    JNULLISH,
    /// `[function this]`: the same for the function; drops both.
    JNULLISH_CALL,
    /// Jump and keep the value unless it is undefined.
    JDEFINED_KEEP,
    /// Drop the value and jump if it is `EMPTY`.
    JEMPTY,

    // Calls
    /// n: `[function this a b] -> [result]`
    CALL,
    /// `[function this array] -> [result]`
    CALL_SPREAD,
    /// n: `[constructor new.target a b] -> [object]`
    NEW,
    /// `[constructor new.target array] -> [object]`
    NEW_SPREAD,
    /// `[class] -> [parent]`: what `super()` calls.
    SUPER_CTOR,
    /// n, scope, rules: like `CALL`, but may be a direct `eval`.
    EVAL,
    /// 0, scope, rules: like `CALL_SPREAD`, but may be a direct `eval`.
    EVAL_SPREAD,
    RET, RET_UNDEF,
    /// `[value this] -> [object]`: what a constructor of a child class gives.
    CTOR_RESULT,
    THIS, CALLEE, NEW_TARGET,
    /// variable, n: ties `arguments` to the first n captured variables.
    MAP_ARGUMENTS,

    // Exceptions
    /// jump: from here on errors go there, with the error on the stack.
    TRY,
    END_TRY,
    /// Removes everything that was pushed after the innermost `TRY`.
    CUT,
    THROW,
    /// number, jump: `[value kind] -> [value]` and jumps if the kind is this number.
    FINALLY_JUMP,
    /// `[value kind] -> []`, throws the value if the kind is 1.
    END_FINALLY,

    // Loops over iterators. The stack holds the iterator, its `next` and whether it ended.
    /// async: `[iterable] -> [iterator next ended]`
    ITER,
    /// jump: `[..] -> [.. value]`, or jumps at the end.
    ITER_NEXT,
    /// `[..] -> [.. promise]`
    ITER_CALL,
    /// jump: `[.. result] -> [.. value]`, or jumps at the end.
    ITER_UNPACK,
    /// n: the next value or undefined; n values are above the iterator.
    ITER_STEP,
    /// n: an array of all other values.
    ITER_REST,
    /// `[..] -> []`
    ITER_CLOSE,
    /// `[.. error]`: closes and throws the error again.
    ITER_CLOSE_THROW,
    /// silent: `[..] -> [result of return or EMPTY]`
    ITER_RETURN,
    CHECK_OBJECT,
    /// `[object] -> [list of keys]`
    FOR_IN,
    /// jump: `[list] -> [list key]`, or jumps at the end.
    FOR_IN_NEXT,

    // Generators
    /// The parameters are ready. A generator stops here until `next` is called.
    START,
    /// jump: `[value] -> [sent value]`. Jumps when the generator is told to return.
    YIELD,
    AWAIT,
    /// `[iterator next received mode] -> [iterator next mode result]`
    DELEGATE,
    /// jump: `[iterator next mode result] -> [iterator next result]`, or
    /// `-> [value mode]` and jumps at the end.
    DELEGATE_CHECK,
    /// `[iterator next result] -> [iterator next received mode]`
    DELEGATE_YIELD,

    // Classes and modules
    /// function: `[parent or EMPTY] -> [class prototype]`
    CLASS,
    /// `[] -> [fields]`
    NEW_FIELDS,
    /// kind: `[fields key start] -> [fields]`
    ADD_FIELD,
    /// `[this fields] -> []`
    RUN_FIELDS,
    IMPORT_META,
    /// `[name options] -> [promise]`
    IMPORT,
}

/// Errors that the code throws by itself.
pub(crate) mod throw_kind {
    pub const NOT_ASSIGNABLE: u32 = 0;
    pub const SUPER_DELETE: u32 = 1;
    pub const SUPER_TWICE: u32 = 2;
}

/// Kinds of class members for `ADD_FIELD`.
pub(crate) mod field_kind {
    /// The start value comes from a function.
    pub const INIT: u32 = 0;
    /// There is no start value, or it is ready.
    pub const VALUE: u32 = 1;
    pub const METHOD: u32 = 2;
    pub const GETTER: u32 = 3;
    pub const SETTER: u32 = 4;
    pub const BLOCK: u32 = 5;
}

pub(crate) fn zigzag(n: i32) -> u32 {
    (n << 1 ^ n >> 31) as u32
}

pub(crate) fn unzigzag(n: u32) -> i32 {
    (n >> 1) as i32 ^ -((n & 1) as i32)
}
