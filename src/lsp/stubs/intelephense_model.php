<?php

// Model は、ないメソッドの呼び出しを Builder に渡す。Intelephense は Model への `@mixin` では
// これを追えないので、よく使うメソッドを注釈で足す。Taso Code が書いたもの。

namespace Illuminate\Database\Eloquent {
    /**
     * @method static static|null find(mixed $id, array|string $columns = ['*'])
     * @method static static findOrFail(mixed $id, array|string $columns = ['*'])
     * @method static static findOrNew(mixed $id, array|string $columns = ['*'])
     * @method static \Illuminate\Database\Eloquent\Collection<int, static> findMany(\Illuminate\Contracts\Support\Arrayable|array $ids, array|string $columns = ['*'])
     * @method static static|null first(array|string $columns = ['*'])
     * @method static static firstOrFail(array|string $columns = ['*'])
     * @method static static firstOrNew(array $attributes = [], array $values = [])
     * @method static static firstOrCreate(array $attributes = [], array $values = [])
     * @method static static updateOrCreate(array $attributes, array $values = [])
     * @method static static create(array $attributes = [])
     * @method static static forceCreate(array $attributes)
     * @method static static|null firstWhere($column, $operator = null, $value = null, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Collection<int, static> get(array|string $columns = ['*'])
     * @method static \Illuminate\Database\Eloquent\Builder<static> where($column, $operator = null, $value = null, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereNot($column, $operator = null, $value = null, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereIn($column, $values, $boolean = 'and', $not = false)
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereNotIn($column, $values, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereNull($columns, $boolean = 'and', $not = false)
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereNotNull($columns, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereBetween($column, iterable $values, $boolean = 'and', $not = false)
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereDate($column, $operator, $value = null, $boolean = 'and')
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereHas($relation, ?\Closure $callback = null, $operator = '>=', $count = 1)
     * @method static \Illuminate\Database\Eloquent\Builder<static> whereDoesntHave($relation, ?\Closure $callback = null)
     * @method static \Illuminate\Database\Eloquent\Builder<static> has($relation, $operator = '>=', $count = 1, $boolean = 'and', ?\Closure $callback = null)
     * @method static \Illuminate\Database\Eloquent\Builder<static> withCount(mixed $relations)
     * @method static \Illuminate\Database\Eloquent\Builder<static> select($columns = ['*'])
     * @method static \Illuminate\Database\Eloquent\Builder<static> join($table, $first, $operator = null, $second = null, $type = 'inner', $where = false)
     * @method static \Illuminate\Database\Eloquent\Builder<static> orderBy($column, $direction = 'asc')
     * @method static \Illuminate\Database\Eloquent\Builder<static> orderByDesc($column)
     * @method static \Illuminate\Database\Eloquent\Builder<static> latest($column = null)
     * @method static \Illuminate\Database\Eloquent\Builder<static> oldest($column = null)
     * @method static \Illuminate\Database\Eloquent\Builder<static> limit($value)
     * @method static int count($columns = '*')
     * @method static bool exists()
     * @method static mixed sum($column)
     * @method static mixed max($column)
     * @method static mixed min($column)
     * @method static \Illuminate\Support\Collection pluck($column, $key = null)
     * @method static \Illuminate\Pagination\LengthAwarePaginator<int, static> paginate($perPage = null, $columns = ['*'], $pageName = 'page', $page = null, $total = null)
     * @method static bool insert(array $values)
     * @method static int upsert(array $values, $uniqueBy, $update = null)
     */
    abstract class Model {}
}
