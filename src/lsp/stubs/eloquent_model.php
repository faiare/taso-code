<?php

// Phpactor の `worse_reflection.additive_stubs` に渡し、本物の Model に注釈だけを足す。
// Model は、ないメソッド（`find`・`create`・`where` など）の呼び出しを Builder に渡す。

namespace Illuminate\Database\Eloquent {
    /** @mixin \Illuminate\Database\Eloquent\Builder<static> */
    abstract class Model {}
}
