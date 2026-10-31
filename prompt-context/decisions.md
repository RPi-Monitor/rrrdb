# Registre des décisions

Une décision n'est consignée ici qu'après validation explicite de l'utilisateur. Une entrée par décision, la plus récente en bas. Une décision remplacée n'est jamais effacée : elle est marquée « remplacée par ADR-xxx ».

Gabarit :

```markdown
## ADR-xxx — <titre> (Pxx, AAAA-MM-JJ)

- **Contexte :** problème posé et options comparées.
- **Décision :** choix retenu.
- **Conséquences :** ce que le choix impose ou exclut.
```

## ADR-001 — Format RRD standard compatible (P01, 2026-10-31)

- **Contexte :** Option A (format RRD standard) vs Option B (format privé). Le lecteur `javascriptrrd` de RPi-Monitor lit directement les fichiers `.rrd` servis bruts par le serveur web.
- **Décision :** Option A — le crate écrit le format binaire RRD standard, lisible par `rrdtool` et `javascriptrrd` sans patch. `rrdtool` reste oracle de test uniquement, jamais dépendance d'exécution.
- **Conséquences :** le layout binaire doit respecter le format RRD (magic float, structures C natives). Un format privé est exclu : il ne remplacerait pas le stockage existant.

## ADR-002 — Versions cibles supportées (P01, 2026-10-31)

- **Contexte :** quelles versions de RRDtool, du format RRD, du lecteur JS et de RPi-Monitor cibler.
- **Décision :** RPi-Monitor 2.13 ; format RRD version `0003` ; `javascriptrrd` embarqué dans RPi-Monitor 2.13 ; RRDtool = version système Debian du paquet `librrds-perl` sur la cible (version exacte figée avec l'oracle en P02/P12).
- **Conséquences :** aucune promesse de compatibilité avec d'autres versions de RRDtool ou d'autres lecteurs. La version exacte de l'oracle sera consignée lors des tests de compatibilité.

## ADR-003 — Types DS de la V1 : GAUGE et DERIVE uniquement (P01, 2026-10-31)

- **Contexte :** l'inventaire P00 montre que seuls GAUGE (82 occurrences) et DERIVE (10) sont émis par les templates embarqués. COUNTER, ABSOLUTE, COMPUTE sont documentés mais absents.
- **Décision :** V1 supporte GAUGE et DERIVE. COUNTER, ABSOLUTE, COMPUTE, DCOUNTER, DDERIVE sont rejetés explicitement avec une erreur structurée (jamais traités comme GAUGE). L'étape P23 prévoit leur extension ultérieure avec tests différentiels.
- **Conséquences :** l'enum des types DS doit être extensible sans rupture d'API. Toute extension exige ses propres tests de sémantique et sa comparaison avec l'oracle.

## ADR-004 — Création sur disque uniquement (P01, 2026-10-31)

- **Contexte :** supporter ou non `rrdcached` / daemon RRD en V1.
- **Décision :** création et mise à jour sur fichier disque uniquement. Aucun support `rrdcached` en V1.
- **Conséquences :** hors périmètre V1 : service daemon, intégration `rrdcached`.

## ADR-005 — Politique fichier existant ou corrompu : responsabilité de l'appelant (P01, 2026-10-31)

- **Contexte :** `rpimonitord` fait `unlink $filename` avant chaque `RRDs::create`. Qui supprime un fichier existant/corrompu ?
- **Décision :** `rrrdb` ne fait aucun `unlink` implicite. Il retourne une erreur structurée (`FileExists` / `CorruptFile`). C'est l'appelant (`rpimonitord`) qui supprime puis recrée, comme il le fait déjà.
- **Conséquences :** le crate reste une bibliothèque neutre ; la politique de remplacement appartient à l'application appelante.

## ADR-006 — Système cible : Linux / Raspberry Pi en priorité (P01, 2026-10-31)

- **Contexte :** multi-plateforme dès le départ ou cible unique prioritaire ?
- **Décision :** Linux / Raspberry Pi en priorité. x86_64 supporté pour les tests de développement. Aucune promesse Windows/macOS en V1.
- **Conséquences :** les tests de portabilité (P62) couvrent Linux x86_64 et ARM. Les autres OS sont hors périmètre.

## ADR-007 — Architectures cibles : armhf, arm64, x86_64 (P01, 2026-10-31)

- **Contexte :** le format RRD reprend le layout C natif (taille de `long`, alignement, endianness) : un fichier armhf (long 32 bits) diffère d'un fichier arm64/x86_64 (long 64 bits). Le magic float permet au lecteur de s'adapter.
- **Décision :** les trois architectures sont cibles. Les tests de compatibilité (P02, P50, P62) doivent couvrir chaque architecture, pas seulement la machine de développement.
- **Conséquences :** le code doit gérer explicitement la taille de `long` et l'endianness ; aucun `std::mem::size_of::<usize>()` implicite dans le format.

## ADR-008 — Liaison Perl ↔ Rust : XS + staticlib (P03, 2026-10-31)

- **Contexte :** `INTEGRATION_PERL.md` §3.2 — bibliothèque statique vs partagée, et mécanisme de liaison Perl (XS recommandé §2). Le prototype P03 devait trancher sur preuves.
- **Décision :** module Perl XS (`ExtUtils::MakeMaker` + `xsubpp`) linkant la **staticlib** Rust directement dans l'extension `.so` — une seule bibliothèque native à installer, aucun `LD_LIBRARY_PATH` requis. La `cdylib` est aussi produite et prouvée (repli si besoin futur). Prouvé par `tests/ffi/run.sh` : appel C statique, C dynamique, et Perl (`abi_version from Perl = 1`).
- **Conséquences :** le paquet installera uniquement l'extension Perl ; le crate expose une ABI C stable (`src/ffi.rs`, versionnée par `rrrdb_abi_version`), aucun objet Rust ne traverse la frontière.
