//! Thread features may store a custom thread `form` (major diameter, pitch, angle, depth, root
//! flat, clearance), a number of `starts` and a start `offset`, and a Unified designation such as
//! `1/4-20 UNC`. Older designs have none of them and mean what they meant: a standard ISO metric
//! thread with one start from the face's end. The last release refuses a design that has them
//! (it asks for an update) instead of rebuilding it as a different thread.
