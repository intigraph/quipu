# Hardware inventory vocabulary

The opt-in shape set `shapes/hardware-inventory.ttl` makes the physical parts of
a machine nodes instead of literal properties on its host. This is source for
review. It is not evidence that a server has loaded the vocabulary, and
`shapes/MANIFEST` classifies the file as `exclude`, so merging it activates
nothing.

## What it defines

| Term | Meaning |
| --- | --- |
| `aegis:HardwareComponent` | One physical part. Requires `rdfs:label`. |
| `aegis:Peripheral` | A subclass: a device attached from outside. Adds optional `usbId`. |
| `aegis:installedIn` | `HardwareComponent` or `Peripheral` to a typed `aegis:Host`, IRI only. |
| `aegis:attachedTo` | `Peripheral` to a typed `aegis:Host`, IRI only. |

These fields are optional, with at most one value each:

- `componentKind`: `motherboard`, `cpu`, `memory`, `gpu`, `disk`, `nic`,
  `display`, `webcam`, `audio-interface`, `printer` or `controller-adapter`. If
  none fits, omit the field and name the part in its label.
- `manufacturer`, `model`, `serialNumber`, `capacity` and `firmwareVersion`:
  strings. Write `capacity` with its unit, for example `"32 GB"`.
- `observedAt`: a timestamp with a zone. Seconds are optional, and a plain
  string or an `xsd:dateTime` is accepted.
- `usbId` (`Peripheral` only): vendor and product in hex, for example
  `0abc:12ef`.

A serial number identifies one physical device. Keep it out of public shares.

## What it reuses

- Hosts keep their existing classes and properties. A link target is an
  `aegis:Host` or one of its declared subclasses, such as `BareMetalHost`.
- `aegis:Component` remains a software component. It is unrelated to
  `HardwareComponent`, and it cannot be the subject of either relation.
- `installedIn` appears in the reasoner documentation as an example relation
  between a package and a container. Where this set is loaded,
  `aegis:installedIn` is reserved for hardware. Use another relation for
  software placement.

## Why it is a separate set

A deployment can serve the core ontology set from an exact pinned digest instead
of this checkout. An edit to that file here would then merge without ever being
served. A separate set has its own name, bytes, activation
and rollback, and it leaves the pinned set unchanged.

## Activate

Activation is a separate, reviewed deployment change. The shapes owner accepts
the exact bytes in the same change that declares them, because a deployment that
asserts its exact list of sets fails on a set that is loaded but undeclared.

1. Before the change, save the served list and vocabulary
   (`POST /shapes` with `{"action":"list"}` and `{"action":"vocabulary"}`).
2. Check that existing data does not already use the new terms. Each of these
   must return no rows, in every graph that the deployment validates:

   ```sparql
   PREFIX aegis: <http://aegis.gastown.local/ontology/>
   SELECT ?s ?o WHERE { ?s aegis:installedIn ?o } LIMIT 1
   ```

   Repeat it for `aegis:attachedTo`, and for
   `?s a aegis:HardwareComponent` and `?s a aegis:Peripheral`.
3. Declare the set in the deployment under the name `hardware-inventory`, with
   the SHA-256 of `shapes/hardware-inventory.ttl` at the reviewed revision. Then
   run the normal rehearsal and apply.
4. Assert the subclass axiom as graph data through the governed write path.
   Loading a shapes file does not do this:

   ```turtle
   @prefix aegis: <http://aegis.gastown.local/ontology/> .
   @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
   aegis:Peripheral rdfs:subClassOf aegis:HardwareComponent .
   ```

## Verify what is served

Every check reads the running server. A merged file proves none of them.

1. `{"action":"list"}` shows the previous sets plus `hardware-inventory`, and
   nothing else changed.
2. `{"action":"get","name":"hardware-inventory"}` returns a `turtle` value whose
   SHA-256 equals the declared digest, if the deployment preserves bytes.
3. `{"action":"vocabulary"}` gains exactly two classes,
   `http://aegis.gastown.local/ontology/HardwareComponent` and
   `http://aegis.gastown.local/ontology/Peripheral`. `Component`, `Host` and
   `BareMetalHost` are still present.
4. This query returns one row with `aegis:HardwareComponent`:

   ```sparql
   PREFIX aegis: <http://aegis.gastown.local/ontology/>
   PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
   SELECT ?parent WHERE { aegis:Peripheral rdfs:subClassOf ?parent }
   ```

5. After the first peripheral is written, `?s a aegis:HardwareComponent` returns
   it. If it does not, step 4 of the activation was missed.

`POST /validate` checks a sample without writing it. Do not write test nodes to
a production graph.

## Re-model existing hosts

Do this only after every check above passes. Work on one host at a time.

1. Read the host's current literal properties and save them.
2. Write one node per physical part, with a stable IRI, a label and its link to
   the existing host IRI. Do not create a second host. Two identical memory
   modules are two nodes.
3. Copy only values that were observed, with their original `observedAt`. Omit
   an unknown field.
4. Count the parts linked to the host and compare them with the saved values.
5. Retract the replaced literal properties only after that comparison. Until
   then both forms can coexist, because the set does not constrain hosts.

## Roll back

- **Before any part is written:** remove the declaration, unload
  `hardware-inventory` and retract the subclass axiom. Confirm that the list and
  vocabulary equal the saved copies.
- **After parts are written:** the nodes stay readable, but new writes of either
  class are refused as unknown types. Restore the host literals from the saved
  copy before retracting any part. Keep the axiom for as long as any
  `Peripheral` node remains.

Reverting this source change alone does not unload a set from a server.

## Limits

- The kind list is closed. Extending it is a reviewed change to the set.
- The shape names each host class. On a write, validation reads the stored type
  of a linked host but not the subclass fact above that type. A new subclass of
  `aegis:Host` must be added to both relation shapes, and a test fails until it
  is.
- A part can have more than one host, for example a shared display. The set does
  not detect a part that moved and kept its old link.
- The native `hardware_inventory_shapes` tests use invented fixtures and an
  in-memory store. They do not establish that any deployment serves the set.
