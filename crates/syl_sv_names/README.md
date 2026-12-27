# syl_sv_names

## Responsibilities

Share one SystemVerilog identifier vocabulary between independently layered tools.

## Inputs

A single unescaped name, as recorded in a hardware declaration.

## Outputs

Case-sensitive keyword and simple-identifier predicates.

## Allowed Dependencies

`std` only.

## Forbidden Dependencies

Other workspace crates and third-party libraries.

## Allowed Responsibilities

Recognize reserved words and the ASCII spelling of bare SystemVerilog names.

## Forbidden Responsibilities

Parsing source text, choosing names for collisions, printing RTL and loading projects.

## Public Surface Policy

`syl_elab` reserves portable module names. `syl_emit` preserves the exact interface
by escaping keywords. Tools generating standalone adapters can require a simple
identifier. These callers share lexical rules and own their respective policies.
