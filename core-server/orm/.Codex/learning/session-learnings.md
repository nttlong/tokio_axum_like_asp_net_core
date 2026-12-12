
## Runtime AST integration - 2026-11-18

Use borrowed descriptor views over owned runtime plans; never leak strings to satisfy static metadata. Commands own query IDs. Keep derived outer-join nullability in its source scope, while lineage expands to physical fields. Compare GROUP BY ASTs structurally so bound parameter expressions do not require inlining. Limit alias expansion before cloning. Use cargo -j 1 when Windows paging is exhausted.
