// The entries of `by_hash::OPT_PASSES`: data only, read by the code there (which says what an
// entry means); not part of the translator's identity (`crate::sources`): each program's cache
// key takes what applies to it (`crate::emit::rules_for`).
//
// A program's clean-up passes (`emit::shader_opt`, the bits of `bitcode::opt`) held to the
// entry's bits, with `LARP_SHADER_OPT` on top: for telling a translator fault from a clean-up
// fault in one program without translating every other again. 0: none.
&[
    // The deferred lighting pass (`whole.rs`): flat 8 x 4-pixel blocks in its output, its console
    // code per lane but for a lane count and a uniform first-lane read. Is it a clean-up pass?
    // (community patch, nullpaste.org/rAgI_uV_eEkj)
    (0xf0c91b4d2578f5bf, 0),
]
