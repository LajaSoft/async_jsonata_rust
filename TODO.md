# Planned work

## Pluggable regex and datetime implementations

- Prioritize datetime, then regex. Keep the current fast native implementations
  as defaults, with their supported behavior and compatibility gaps documented.
- Expose public provider interfaces so applications can supply their own
  implementations for broader compatibility or specialized requirements.
- Configure providers per evaluator, without process-global mutable settings.
- Cover regex compilation, matching, captures and JSONata matcher iteration;
  cover datetime picture preparation, parsing and formatting, including integer
  picture operations used by the datetime functions.
- Prepare literal regexes and datetime pictures once with the selected provider.
  Share prepared objects across expression clones; use the same provider for
  dynamic patterns and pictures at evaluation time.
- Preserve custom function overrides, JSONata errors and undefined results.
- Validate the default and replacement providers against the official suite and
  focused tests for captures, Unicode, date masks, timezones and invalid input.
  Measure preparation and evaluation separately against JavaScript.

Benchmark reference: JSONata 2.2.2 uses its own datetime picture parser and the
JavaScript engine's built-in `RegExp`. No separate new datetime library was
identified in the inspected implementation.
