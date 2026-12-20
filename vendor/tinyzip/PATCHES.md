This is the library source and README from [tinyzip 0.4.0](https://github.com/lovasoa/tinyzip/tree/26cdbc441d5db08ac26bfbd7ba23557707d8524a)
(MIT). Development dependencies, tests and benchmarks are omitted.

Sinopia uses the `sinopia-tinyzip` package under the `tinyzip` dependency name so the portable
reader and filesystem adapter share the same Reader trait in both workspace and registry builds.
The only library change is a 1 KiB overlapping
reverse scan for the ZIP footer and the ZIP64 fallback signature, preserving
the upstream search ranges. Remove the patch once upstream supports bounded
scratch space. Regression tests live in sinopia-core.
