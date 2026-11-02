# Expressions in value fields

Every value field that takes an expression (sketch dimensions, extrude distances, thread
parameters, Move/Copy distances and angles, primitive sizes, and the rest) uses the same safe
expression parser (`crates/doc/src/expr.rs`). It only knows numbers, units, parameters,
`+ - * /`, `%`, `^`, parentheses, unary signs and a fixed list of functions; it never runs code.

## Absolute values

| Typed | Result |
|---|---|
| `50 / 2` | 25 (in the field's unit: 25 mm in a length field) |
| `50 mm / 2` | 25 mm |
| `(20 + 10) / 3` | 10 |
| `1 in + 5 mm` | 30.4 mm |
| `width / 2` | half of the parameter `width`, kept as a live expression |

Units are checked: a length field refuses an angle (`10 deg`) or an area (`2 mm * 3 mm`), an
angle field refuses a length. Division by zero, results that are not finite numbers and
malformed text are refused with an inline message, and the model keeps its last valid state.
Parameter cycles are refused when the parameter is defined.

## Relative edits

Typing an operator first changes the value the field had when its edit began:

| Field held | Typed | Committed |
|---|---|---|
| `50 mm` | `/2` | `25 mm` |
| `50 mm` | `*3` | `150 mm` |
| `50 mm` | `+=5 mm` | `55 mm` |
| `50 mm` | `-=1 in` | `24.6 mm` |
| `width` | `/2` | `(width) / 2` (still follows the parameter) |

- `/x` and `*x` divide and multiply; `+=x` and `-=x` add and subtract. A plain leading `+` or `-`
  is a sign (`-5` is minus five), never a relative edit; this is the one ambiguous case and the
  rule is fixed so nothing is guessed.
- The starting value is the field's text when it got the keyboard. The edit is applied once,
  when the field commits (Enter, Tab or a click elsewhere): the text is replaced by the result,
  so Enter followed by the focus leaving does not divide twice, and typing or previews never
  apply it.
- A relative edit that can't give a plain value (dividing by zero, a length times a length) is
  left as the full expression, which the field refuses as usual; the model is unchanged.

## Decimal separators

A decimal point always works. A decimal comma is accepted for a number on its own (`2,5 mm`)
in every language, including Português (Brasil) and Русский; inside function arguments
(`max(2, 3)`) the comma separates arguments, so write `2.5` there.
