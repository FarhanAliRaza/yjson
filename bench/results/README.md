# Local benchmark evidence

The current default Mojo encoder/decoder measurements are in
[the production migration report](mojo-default/README.md), including original and compact
decoding, typed construction, features, Python types, NumPy, and synthetic shapes.
The measurements below are earlier snapshots and retain their original environments.

Measured on AMD Ryzen 5 5600 (AVX2), CPython 3.12.13, Mojo 1.1.0 and
orjson 3.12.0. The extension hash is recorded in the reports.
Absolute project paths have been normalized to relative paths in these copies;
timing samples and hashes are preserved. Generated binaries and historical
framework checkouts are excluded.

## pydantic and jiter (yjson 0.3.3)

[Raw results](pydantic-jiter.json) / [chart](pydantic-jiter.png). Measured with
`bench/bench_pydantic.py` on an Intel Xeon at 2.30 GHz (4 shared cores), CPython 3.13.18,
yjson 0.3.3 from PyPI, orjson 3.13.0, msgspec 0.23.0, pydantic-core 2.50.5 and jiter 0.21.0.
pydantic serializes with `pydantic_core.to_json` and parses with `jiter.from_json`. 12 rotated
rounds of at least 25 ms, median per call, outputs checked equal before timing.

Geometric mean over the 14 documents, relative to orjson (higher is faster):

| Library | dumps | loads |
| --- | ---: | ---: |
| yjson | 1.25× | 1.22× |
| orjson | 1.00× | 1.00× |
| msgspec | 0.67× | 0.88× |
| pydantic_core.to_json / jiter | 0.35× | 0.96× |

yjson is the fastest on all 28 cells. jiter runs its key cache in its default mode. Going
through `pydantic.TypeAdapter(Any)` adds validation on top of jiter: `validate_json` drops to
0.47× of orjson and `dump_json` is 0.36×.

Milliseconds per call (lower is better):

| Document | yjson dumps | orjson dumps | msgspec dumps | pydantic dumps | yjson loads | orjson loads | msgspec loads | jiter loads |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| apache_builds | 0.024 | 0.033 | 0.061 | 0.151 | 0.125 | 0.151 | 0.163 | 0.131 |
| canada | 2.01 | 2.16 | 3.19 | 4.96 | 3.92 | 4.45 | 5.06 | 4.84 |
| citm_catalog | 0.323 | 0.405 | 0.478 | 1.30 | 1.49 | 1.88 | 2.55 | 2.24 |
| github_events | 0.012 | 0.018 | 0.028 | 0.066 | 0.053 | 0.060 | 0.067 | 0.056 |
| gsoc-2018 | 0.825 | 0.841 | 1.66 | 2.65 | 2.34 | 4.41 | 3.26 | 2.67 |
| instruments | 0.053 | 0.073 | 0.097 | 0.247 | 0.215 | 0.244 | 0.300 | 0.283 |
| marine_ik | 2.88 | 4.05 | 5.76 | 8.70 | 6.38 | 7.28 | 7.97 | 8.04 |
| mesh | 0.688 | 1.06 | 1.43 | 2.05 | 1.35 | 1.49 | 1.79 | 1.63 |
| mesh.pretty | 0.699 | 0.950 | 1.42 | 2.06 | 1.88 | 2.08 | 2.43 | 2.14 |
| numbers | 0.142 | 0.184 | 0.307 | 0.449 | 0.164 | 0.176 | 0.242 | 0.217 |
| random | 0.350 | 0.422 | 0.501 | 1.13 | 1.13 | 1.36 | 1.50 | 1.57 |
| twitter | 0.251 | 0.274 | 0.427 | 0.801 | 0.746 | 0.963 | 1.13 | 1.10 |
| twitterescaped | 0.248 | 0.270 | 0.420 | 0.846 | 0.840 | 0.981 | 1.35 | 1.31 |
| update-center | 0.375 | 0.392 | 0.645 | 1.12 | 1.16 | 1.56 | 1.36 | 1.40 |

## General serialization

[Full report](general-benchmark.json) / [text summary](general-benchmark.txt).
40 alternating paired runs, a common batch calibrated to at least 25 ms, CPU 2,
and GC disabled during timing. Output is byte-identical on all 14 corpus files.
The corpus geometric mean is **1.307×** relative to orjson. Ratios above 1
mean mojson is faster. Quartiles describe sample spread, not confidence intervals.

| Case | Median ratio | Middle half |
| --- | ---: | ---: |
| apache_builds | 1.35× | 1.31–1.38 |
| canada | 1.00× | 0.97–1.02 |
| citm_catalog | 1.01× | 0.99–1.04 |
| github_events | 1.33× | 1.29–1.39 |
| gsoc-2018 | 1.30× | 1.27–1.33 |
| instruments | 1.34× | 1.31–1.36 |
| marine_ik | 1.25× | 1.23–1.27 |
| mesh | 1.35× | 1.34–1.37 |
| mesh.pretty | 1.36× | 1.34–1.38 |
| numbers | 1.50× | 1.47–1.52 |
| random | 1.38× | 1.36–1.40 |
| twitter | 1.35× | 1.34–1.38 |
| twitterescaped | 1.38× | 1.36–1.41 |
| update-center | 1.51× | 1.44–1.55 |
| small dict | 1.15× | 1.13–1.16 |
| empty dict | 1.00× | 0.98–1.02 |
| int | 1.07× | 1.04–1.08 |
| float | 1.12× | 1.09–1.14 |
| short string | 1.14× | 1.12–1.19 |
| mixed list | 1.18× | 1.15–1.20 |

To reproduce after building:

```bash
.venv-bench/bin/python tools/fetch_corpus.py
.venv-bench/bin/python bench/bench_paired.py build/jsonexamples --cpu 2 --pairs 40 --batch-ms 25 --micro --output build/general-benchmark.json
```

## CPython 3.11 - 3.15 (version port)

[Reports](python-versions/): `regression-3.12.*` and `paired-3.1x.*`.
Supported range: 3.11 through 3.15. 3.10 reached end of life in October 2026
and was not ported.
Measured in a shared cloud container (Intel(R) Xeon(R) Processor @ 2.80GHz, AVX2 build, CPU 2 pinned,
40 alternating pairs, batches of at least 20 ms), Mojo 1.1.0, orjson 3.12.0 on
every interpreter: CPython 3.11.15, 3.12.3, 3.13.14, 3.14.8 and 3.15.0rc3. The container
is slower and noisier than the desktop runs above, so compare columns here with
each other rather than with the table above.

`regression-3.12` loads the build from before the version port (commit
`0f0944d`) and the current build in one process on CPython 3.12: corpus
geometric mean **1.178×** (current / original). The port itself changed nothing
(measured 1.002× before the performance work below, with identical 3.12 machine
code in the hot paths); the gain comes from the encoder improvements. The
encoder's absolute times are flat across interpreters: the hot paths differ only
by compile-time constants, and the ratios below move with orjson's own speed
on each interpreter.

| Case | 3.11 | 3.12 | 3.13 | 3.14 | 3.15 |
| --- | ---: | ---: | ---: | ---: | ---: |
| apache_builds | 1.26× | 1.38× | 1.27× | 1.25× | 1.33× |
| canada | 1.07× | 1.12× | 1.04× | 1.05× | 1.09× |
| citm_catalog | 1.21× | 1.26× | 1.24× | 1.28× | 1.26× |
| github_events | 1.44× | 1.32× | 1.38× | 1.34× | 1.35× |
| gsoc-2018 | 1.09× | 1.15× | 1.13× | 1.14× | 1.08× |
| instruments | 1.73× | 1.44× | 1.47× | 1.53× | 1.51× |
| marine_ik | 1.16× | 1.20× | 1.21× | 1.24× | 1.24× |
| mesh | 1.16× | 1.23× | 1.20× | 1.25× | 1.28× |
| mesh.pretty | 1.21× | 1.28× | 1.25× | 1.29× | 1.32× |
| numbers | 1.30× | 1.41× | 1.51× | 1.53× | 1.54× |
| random | 1.37× | 1.40× | 1.39× | 1.43× | 1.41× |
| twitter | 1.38× | 1.39× | 1.37× | 1.36× | 1.41× |
| twitterescaped | 1.36× | 1.32× | 1.38× | 1.38× | 1.42× |
| update-center | 1.31× | 1.36× | 1.34× | 1.33× | 1.25× |
| small dict | 1.20× | 1.18× | 1.22× | 1.11× | 1.22× |
| empty dict | 1.04× | 1.13× | 1.18× | 1.07× | 1.15× |
| int | 1.17× | 1.18× | 1.28× | 1.13× | 1.22× |
| float | 1.21× | 1.21× | 1.24× | 1.23× | 1.23× |
| short string | 1.17× | 1.28× | 1.28× | 1.17× | 1.27× |
| mixed list | 1.12× | 1.20× | 1.18× | 1.16× | 1.21× |
| corpus geomean | 1.28× | 1.30× | 1.29× | 1.31× | 1.31× |

To reproduce, build for each interpreter (see the README), then:

```bash
.venv-bench/bin/python bench/bench_regression.py --cpu 2 --pairs 40 --batch-ms 20 --output build/bench/regression-3.12.json
.venv-py3.14/bin/python bench/bench_paired.py build/jsonexamples --cpu 2 --pairs 40 --batch-ms 20 --micro --output build/bench/paired-3.14.json
```

## Profile-driven encoder improvements (CPython 3.14)

[Reports](python-versions/): `shapes-3.14-before.*`, `shapes-3.14-after.*`,
`regression-3.14-perf.*`. Method: `bench/bench_shapes.py` times mojson against
orjson on synthetic payloads that each isolate one code path; callgrind
(instruction counts and line attribution on a line-table build) located the
cost; every candidate was built as a separate variant and measured against the
previous one with `bench_regression.py` (alternating pairs, one process) and,
where timing noise was in doubt, with deterministic instruction counts. The
"before" build is commit `3fc7e09` (the version port, no performance changes).

Findings and changes, in the order they were made:

- **3.14 small-int cache.** On 3.14+ the cached small ints carry an
  immortality bit in `lv_tag`; the 4-wide integer batch's tag test rejected
  them, so lists of small ints took the scalar writer at 0.72× of orjson.
  Masking the bit: 1.35×.
- **Literals and empty containers.** `true`/`false`/`{}`/`[]` list items and
  dict values went through the generic dispatch and a nested call; written
  inline they go from about 0.3× to 0.85–0.9×.
- **Dict entries straight from the key table.** `PyDict_Next` cost about 50
  instructions per entry; unicode-keyed combined tables are now walked
  directly (layout identical on 3.11–3.15, asserted by the C shim), with the
  table re-validated after any nested call. Keeping the walker to two words
  mattered: a five-word version spilled the dict loop's registers and lost
  10% on dict-heavy files, which the deterministic counts did not show.
- **Short leaf lists of floats** (coordinate pairs) are written in place:
  canada +10%.
- **Native records for sorted and non-str keys.** The C shim snapshots the
  entries, converts int/float/bool/None keys to text without temporary Python
  strings, and sorts with an inlined insertion/quicksort instead of `qsort`
  callbacks (glibc's callback mergesort, `memcmp` and refcounting were four
  times the cost of writing the dict). `OPT_SORT_KEYS` 0.48× → 1.04×,
  `OPT_NON_STR_KEYS` 0.34× → 1.52×.
- **`OPT_INDENT_2` on the compact writers** as a compile-time variant instead
  of the generic walker: 0.69× → 1.51×. The generic walker now serves only
  `OPT_STRICT_INTEGER` and `OPT_PASSTHROUGH_SUBCLASS`.
- **Containers first in the type dispatch.** The list and dict loops write
  every scalar inline, so the generic dispatch is reached almost only for
  nested containers; testing dict and list before str/int/float/None/bool
  saves five compares per container. Corpus neutral (+0.6%, fewer
  instructions), lists of empty containers 0.83× → 0.95–0.97×, single-key
  nested dicts 0.78× → 0.89×, 3-key dicts 1.21× → 1.31×.

Not changed, with reasons: the float formatter (already the zmij core, about
300 instructions per 17-digit value; orjson now uses zmij as well), and long
and escape-heavy strings (memory bound, at parity).

Tried and rejected: a branch-free path for `null`/`true`/`false`. Lists mixing
`True`, `False` and `None` at random run at 0.57× because the test that
separates `None` from the bools is a data-dependent branch (homogeneous lists
of any of the three are at 0.7×, so the rest is the per-element loop cost).
Choosing the literal with masks and testing both singletons in one non-short-
circuit expression brought that shape to 1.0×, but the type pointer it needs
is either a loop-invariant register (which spills the list loop's hot state)
or a load per element; both variants cost 3% on the corpus in paired runs
with the roles swapped, and a third attempt that hoisted the pointer in the
list loop only cost 1.5% and gave back the empty-container gain, so the
compact loops keep the branch. Exponential
back-off after a failed SIMD batch (for lists mixing ints with other types)
was rejected the same way: one more live counter cost the integer array files
8%.

### Other libraries

[all-libraries-3.14.txt](python-versions/all-libraries-3.14.txt):
`bench/bench_all_libraries.py` on 3.14 (best of 21 rotated rounds, CPU 2;
less robust than the paired method, so mojson's own column differs slightly
from the paired tables above). Speed relative to orjson, corpus geomean:

| mojson | orjson | msgspec 0.22 | ujson 6.0 | python-rapidjson 1.25 | json (stdlib) | simplejson 4.2 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1.15× | 1.00× | 0.59× | 0.19× | 0.12× | 0.10× | 0.07× |

orjson is the fastest of the other serializers on this workload; msgspec's
encoder is next. Both read CPython objects directly and use the same class of
algorithms (zmij floats, SIMD escape scans, direct dict iteration), so the
remaining differences are in dispatch and per-element overhead rather than in
a different algorithm.

Corpus, 3.14, before the performance work → current (same process, 40 pairs):
geometric mean **1.184×**. twitter 1.37×, twitterescaped 1.35×, instruments
1.39×, random 1.32×, update-center 1.29×, github_events 1.29×, citm_catalog
1.22×, apache_builds 1.22×, canada 1.10×, marine_ik 1.08×; the numeric array
files (mesh, numbers) are unchanged within noise.

Shapes on 3.14, orjson time / mojson time (before → after):

| Shape | Before | After |
| --- | ---: | ---: |
| float pairs x10k (canada) | 0.95× | 1.14× |
| float pairs as tuples x10k | 1.03× | 1.12× |
| floats x10k flat | 1.24× | 1.28× |
| short floats x10k | 1.22× | 1.24× |
| small ints x10k | 0.73× | 1.36× |
| large ints x10k | 2.01× | 1.91× |
| mixed scalars x10k | 0.87× | 0.84× |
| ascii str 8 x2k | 1.15× | 1.11× |
| ascii str 32 x2k | 1.26× | 1.15× |
| ascii str 128 x2k | 1.21× | 1.15× |
| ascii str 1024 x2k | 1.00× | 0.97× |
| ascii str 128 escapes x2k | 0.95× | 0.95× |
| unicode str 32 x2k | 1.10× | 0.99× |
| dict 3 str keys x2k | 1.00× | 1.28× |
| dict 20 str keys x500 | 1.04× | 1.58× |
| dict 20 str->str x500 | 1.14× | 1.60× |
| dict 100 int values x100 | 0.88× | 1.22× |
| nested dict depth 6 x500 | 0.86× | 0.86× |
| list of empty dicts x10k | 0.30× | 0.97× |
| list of empty lists x10k | 0.26× | 0.99× |
| bools and none x10k | 0.33× | 0.57× |
| wide dict 10k keys | 0.87× | 1.18× |
| wide dict 10k str values | 0.88× | 1.10× |
| dict with float pair values x2k | 1.05× | 1.15× |
| str keys sorted x500 | 0.48× | 0.99× |
| nonstr keys unsorted x500 | 0.36× | 1.53× |
| nonstr keys sorted x500 | 0.36× | 1.51× |
| indent 2 dict 20 keys x500 | 0.67× | 1.58× |

### Algorithms from the literature, and whether they apply

Surveyed for the remaining cost centers (floats, integers, string escaping,
type dispatch). Sources are linked from the main README's credits where used.

- **Shortest float formatting.** The frontier is Schubfach (Giulietti 2020)
  and its descendants: Dragonbox (Jeon), Tejú Jaguá (Neri, about 27% faster
  than Dragonbox and 2× Ryū), yy (ibireme) and xjb (2025 preprint), which
  the Żmij library combines into one 64×128-bit multiplication per double
  with SIMD digit output. mojson already ports Żmij's core and digit output,
  and orjson 3.12 now uses Żmij as well, so both sit on the same algorithm;
  canada and numbers are at 1.05–1.5× of orjson by loop structure, not by
  the conversion. A 2026 experimental review (Champagne Gareau, *Software:
  Practice and Experience*) covers the same family; it was not reachable from
  this environment, so the ranking above is from the libraries' own
  published benchmarks.
- **Integer formatting.** Champagne Gareau & Lemire, *Converting an Integer
  to a Decimal String in Under Two Nanoseconds* (2026): all eight digits of
  a value below 10^8 from two AVX-512 IFMA multiply-add instructions
  (`vpmadd52lo/hi` with per-lane reciprocals of 10^k), 1.4–2× the best
  table-based writers. It needs AVX-512 IFMA (Ice Lake / Zen 4 and newer);
  the machine used here has AVX-512 F/BW/VL but not IFMA, and the
  comparison target is a wheel without it, so it was not adopted. mojson's
  4-wide batch (Żmij's 16-bit-lane BCD trick) is the AVX2 equivalent and
  already writes small ints at 1.35× and large ints at 1.9× of orjson.
- **String escaping.** Lemire, *Escaping strings faster with AVX-512*
  (2022): expand 32 bytes to 64 with interleaved zeros, blend the escape
  characters in, then `vpcompressb` the unused bytes out, at 8.5 GB/s against
  2 GB/s for a lookup-table SIMD scan. It requires AVX-512 VBMI2, absent
  here. The portable part of the idea, producing the escape mask directly in
  a k-register (`vpcmpub`) instead of `pmovmskb`, needs only AVX-512BW/VL,
  is what orjson's wheel uses when the CPU allows, and was tried here: the
  escape scan gained a 64-byte k-mask variant and the build an `MCPU` knob.
  Built for x86-64-v4 on this Xeon (AVX-512 F/BW/VL, Cascade Lake class) the
  whole module came out 6% slower (corpus geomean 0.941×, every file down):
  the compiler widens all SIMD code to 512-bit registers (about 3,900 zmm
  instructions), which on this CPU generation lowers the clock for heavy
  512-bit use, and the string shapes themselves were mixed (+5% on 128-byte
  strings, −6% with escapes, −20% on non-ASCII). The default build stays
  AVX2; `MCPU=x86-64-v4 ./build.sh` is an opt-in for CPUs without that
  penalty (Sapphire Rapids, Zen 4 and newer), untested here.
- **Type dispatch.** Ertl & Gregg (2003) on indirect-branch misprediction
  in interpreters, and Rohou, Swamy & Seznec, *Branch prediction and the
  performance of interpreters: don't trust folklore* (2015): modern TAGE-
  class predictors handle dispatch on repeating patterns well, and nothing
  predicts a uniformly random type sequence. That matches the measurements:
  homogeneous lists dispatch at full speed, random mixes pay one mispredict
  per element in every library, and the branch-free literal path tried above
  removed it only by adding a per-element cost elsewhere.
- **Not applicable.** Zero-copy and schema-driven serialization work
  (Cornflakes, Cap'n Proto-style layouts, FlatBuffers) avoids text entirely;
  simdjson's parsing results (Langdale & Lemire 2019) concern the decoder,
  which mojson delegates to the standard library by design.

## Reflex PR 6116, rerun on the current build

[Reports](python-versions/): `socket-reflex-benchmark-3.12.*`, `reflex-options-3.12.*`.
Same procedure as [REFLEX.md](https://github.com/FarhanAliRaza/yjson/blob/v0.1.1/bench/REFLEX.md) (the PR head `f2b00b4` checked out
with git instead of a source archive, `uv sync --frozen --extra orjson` on
CPython 3.12.3, orjson 3.12.0), in the cloud container used for the tables
above, so absolute times are slower than the desktop run below and only the
ratios compare. Validation before timing: 142 PR codec tests with each
backend, 14 selected app tests, 8 wire semantic checks (4 byte-identical; the
rest differ only in float spelling, `1e-07` vs `1e-7`), and 3,000 fuzzed
native wire packets with the stdlib fallback disabled, all passing.

| Workload | orjson µs | mojson µs | Ratio [quartiles] | Desktop run |
| --- | ---: | ---: | ---: | ---: |
| socket encode / 5 rows | 4.28 | 3.00 | 1.43× [1.40–1.47] | 1.64× |
| socket encode / 500 rows | 183.6 | 59.8 | 3.05× [2.97–3.13] | 3.54× |
| socket None / 500 rows | 997.9 | 58.6 | 15.9× [15.1–17.3] | 11.65× |
| socket special values | 27.9 | 3.4 | 8.04× [7.42–8.45] | 6.52× |
| artifact compact | 92.3 | 77.0 | 1.18× [1.13–1.24] | 1.14× |
| artifact indent | 102.6 | 87.5 | 1.18× [1.15–1.20] | 0.99× |
| artifact sorted | 110.2 | 115.5 | 0.95× [0.94–0.98] | 0.98× |
| wire 3 events / 5 rows | 499.4 | 497.6 | 1.01× [0.99–1.03] | 1.01× |
| wire 3 events / 500 rows | 3949 | 3493 | 1.12× [1.04–1.20] | 1.18× |

The indented artifact moved from parity to 1.18× with the indent work above.
The sorted artifact is the one Reflex workload still behind (0.95×): 500 small
row dicts, each sorted through the native records path, where the per-dict
C call and reference counting outweigh the sort itself. The stdlib `json`
rows of the report (0.04–1.25×) are the PR's own fallback codec, kept for
reference. Options-only run, 500-row native payload: no flags 1.37×,
passthrough 1.38×, socket flags 2.17× (was 2.22× on the desktop).

## Reflex PR 6116, every event workload

[Reports](python-versions/): `reflex-all-events-3.12.*`,
`reflex-event-default-share-3.12.txt`. `bench_reflex.py --all-events` runs
each workload of the PR's `tests/benchmarks/test_event_processing.py` through
the real `BaseStateEventProcessor` and `StateManagerMemory`, with every
emitted delta encoded by the app's `_sio_dumps` (orjson vs the mojson socket
path), 40 alternating pairs of at least 25 ms on CPython 3.12.3. The
fixture's `nested_elements` var is quadratic in the counter, so the counter
is reset to its initial value after each run; the deltas then stay the size
CodSpeed's single round sees (the unbounded version exhausted memory on the
100-event burst). "Encode" is the time to encode that run's captured packets
alone, under orjson, and its share of the orjson workload time.

| Workload | orjson µs | mojson µs | Ratio [quartiles] | Encode µs | Encode share |
| --- | ---: | ---: | ---: | ---: | ---: |
| event cold / 1 event | 645 | 656 | 1.00× [0.97–1.05] | 34 | 5% |
| event warm / 1 event | 443 | 464 | 0.97× [0.89–1.01] | 34 | 8% |
| burst same token / 10 events | 3642 | 3639 | 1.00× [0.95–1.05] | 441 | 12% |
| burst independent / 10 events | 3175 | 3183 | 1.00× [0.96–1.02] | 344 | 11% |
| burst same token / 100 events | 84618 | 83649 | 0.99× [0.42–2.35] | 18254 | 22% |
| burst independent / 100 events | 32962 | 34191 | 0.99× [0.93–1.06] | 3665 | 11% |
| counter batch / 4 events | 1279 | 1283 | 1.00× [0.97–1.03] | 138 | 11% |
| table batch / 6 events | 55447 | 55321 | 1.01× [0.97–1.03] | 7946 | 14% |
| on_event router_data / 10 events (control) | 164 | 165 | 1.00× [0.97–1.02] | | |

Every event workload is at parity (0.97–1.01×), and the two codecs' encode-only
times are equal too (34 µs each for the warm delta). The reason is in
`reflex-event-default-share-3.12.txt`: these deltas are mostly
`NestedElement` pydantic models and table row objects, which both codecs hand
to Reflex's Python `default()` serializer. The warm delta (1.1 KB) makes 19
`default()` calls and costs 34 µs to encode with either codec, but the same
packet pre-converted to plain dicts costs 4.1 µs with orjson and 2.8 µs with
mojson. The three table deltas (130 KB, 1,670 `default()` calls) cost 3.8 ms
with either codec, 328 µs (orjson) and 124 µs (mojson) as plain data. JSON
writing is therefore 3–12% of the encode call and encoding is 5–22% of the
workload, so the codec can move these rows by about 1% at most, below the
pair-to-pair noise. The 100-event same-token burst serializes 100 events
through one state lock, which is why its quartiles are wide. The row that
rewards the codec is the one with plain data, `wire 3 events / 500 rows`
(1.11×, 500 row dicts per delta). The control row has no encoding and is
flat, as expected.

## Reflex PR 6116

[Integration and reproduction details](https://github.com/FarhanAliRaza/yjson/blob/v0.1.1/bench/REFLEX.md).
The orjson baseline keeps the original PR socket codec; the mojson integration
replaces its stdlib retry with native socket serialization. Socket gains include
that framework change. Full event processing excludes network and rendering.

- [Paired benchmarks](socket-reflex-benchmark.json) / [text summary](socket-reflex-benchmark.txt)
- [Validation summary](socket-reflex-validation.json)
- [Fallback-disabled packet validation](socket-native-validation.json)
- [Profile summary](socket-profile-summary.json)
- [Default-path regression](socket-regression.json) / [text summary](socket-regression.txt)
- [Browser evidence](socket-reflex-browser.json)

These measurements describe this machine and these payloads. Sorted Reflex
artifacts remain about 2% slower; indentation is around parity.
