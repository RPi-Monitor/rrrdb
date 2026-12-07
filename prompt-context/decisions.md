# Registre des décisions

Une décision n'est consignée ici qu'après validation explicite de l'utilisateur. Une entrée par décision, la plus récente en bas.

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
- **Conséquences :** le layout binaire doit respecter le format RRD (magic float, structures C natives). Un format privé est exclu : il ne serait pas lisible par `javascriptrrd`.

## ADR-002 — Versions cibles supportées (P01, 2026-10-31)

- **Contexte :** quelles versions du format RRD, du lecteur JS et de l'oracle de test cibler.
- **Décision :** format RRD version `0003` ; consommateur cible = `javascriptrrd` embarqué dans RPi-Monitor 2.13 ; RRDtool = version système Debian du paquet `librrds-perl` sur la cible, utilisée comme oracle de test uniquement (version exacte figée avec l'oracle en P02/P12).
- **Conséquences :** aucune promesse de compatibilité avec d'autres lecteurs ou d'autres versions de RRDtool. La version exacte de l'oracle sera consignée lors des tests de compatibilité.

## ADR-003 — Types DS de la V1 : GAUGE et DERIVE uniquement (P01, 2026-10-31)

- **Contexte :** les templates embarqués de RPi-Monitor n'émettent que GAUGE (82 occurrences) et DERIVE (10). COUNTER, ABSOLUTE, COMPUTE sont documentés mais absents.
- **Décision :** V1 supporte GAUGE et DERIVE. COUNTER, ABSOLUTE, COMPUTE, DCOUNTER, DDERIVE sont rejetés explicitement avec une erreur structurée (jamais traités comme GAUGE). L'étape P22 prévoit leur extension ultérieure avec tests différentiels.
- **Conséquences :** l'enum des types DS doit être extensible sans rupture d'API. Toute extension exige ses propres tests de sémantique et sa comparaison avec l'oracle.

## ADR-004 — Écriture sur disque uniquement (P01, 2026-10-31)

- **Contexte :** supporter ou non `rrdcached` / daemon RRD en V1.
- **Décision :** création et mise à jour sur fichier disque uniquement. Aucun support `rrdcached` en V1.
- **Conséquences :** hors périmètre V1 : service daemon, intégration `rrdcached`.

## ADR-005 — Politique fichier existant ou corrompu : erreur par défaut, remplacement opt-in (P01, 2026-10-31)

- **Contexte :** qui décide de supprimer un fichier `.rrd` existant ou corrompu avant recréation ?
- **Décision :** `rrrdb` ne fait aucun `unlink` implicite. Par défaut, `create` sur un chemin existant retourne une erreur structurée (`FileExists`) ; un remplacement explicite doit être demandé via une option dédiée de l'API (`CreateSpec`), et un fichier corrompu en lecture retourne `CorruptFile`.
- **Conséquences :** le crate reste une bibliothèque neutre et sûre par défaut ; la politique de remplacement appartient à l'application appelante, via un choix explicite et journalisable.

## ADR-006 — Système cible : Linux / Raspberry Pi en priorité (P01, 2026-10-31)

- **Contexte :** multi-plateforme dès le départ ou cible unique prioritaire ?
- **Décision :** Linux / Raspberry Pi en priorité. x86_64 supporté pour les tests de développement. Aucune promesse Windows/macOS en V1.
- **Conséquences :** les tests de portabilité (P62) couvrent Linux x86_64 et ARM. Les autres OS sont hors périmètre.

## ADR-007 — Architectures cibles : armhf, arm64, x86_64 (P01, 2026-10-31)

- **Contexte :** le format RRD reprend le layout C natif (taille de `long`, alignement, endianness) : un fichier armhf (long 32 bits) diffère d'un fichier arm64/x86_64 (long 64 bits). Le magic float permet au lecteur de s'adapter.
- **Décision :** les trois architectures sont cibles. Les tests de compatibilité (P02, P50, P62) doivent couvrir chaque architecture, pas seulement la machine de développement.
- **Conséquences :** le code doit gérer explicitement la taille de `long` et l'endianness ; aucun `std::mem::size_of::<usize>()` implicite dans le format.

## ADR-008 — Livrable : bibliothèque Rust pure, API 100 % typée (P01, 2026-10-31)

- **Contexte :** le crate devait-il être branché dans `rpimonitord` via un pont Perl/XS (FFI C, module `RPiMonitor::RRD::Rust`, `install.sh`) ? Cette piste est abandonnée : ce qui importe est la compatibilité du fichier produit avec le lecteur `javascriptrrd`, pas le remplacement du code Perl appelant.
- **Décision :** le livrable est une **bibliothèque Rust pure**. Pas de FFI, pas d'en-tête C, pas de module Perl, pas de binaire CLI. L'API publique est 100 % typée (`CreateSpec`, `UpdateValue`, `Timestamp`, enum `Error`) : aucun parseur de chaînes façon RRDtool (`N:valeur`, `DS:...`) n'est exposé. Le consommateur cible unique du fichier `.rrd` produit est `javascriptrrd`.
- **Conséquences :** pas de répertoire `include/` ni `perl/` dans le dépôt ; pas d'étape de pont Perl ni d'installation dans RPi-Monitor. Le contrat d'entrée d'`update` est défini par les types Rust (valeur connue `f64` ou inconnue `U`), pas par une chaîne parsée. `rrdtool` reste oracle de test uniquement.

## ADR-009 — Couverture : mesure des branches sur nightly, exclusions 32 bits documentées (audit, 2026-10-31)

> **Remplacé par ADR-013 (P30, 2026-11-01)** : la métrique de référence est désormais la couverture **combinée multi-largeurs** (x86_64 + proxy 32 bits), qui atteint 100 % lignes/branches **sans exclusion** ; la partie « exclusions 32 bits » de cet ADR est caduque. Seule reste valable la règle : la couverture de branches est mesurée sur nightly (`--branch`).

- **Contexte :** `STRATEGIE_TESTS.md` §2 exige 100 % de lignes/régions/branches. La couverture de branches (`-Z coverage-options=branch`) exige une toolchain nightly ; la toolchain épinglée (`rust-toolchain.toml`, 1.97.1 stable) la refuse. Mesure effectuée avec `cargo +nightly llvm-cov --branch --all-targets` (cargo-llvm-cov 0.9.1).
- **Décision :** la couverture de branches est mesurée avec `cargo +nightly llvm-cov --branch --all-targets` ; la CI devra épingler une nightly pour cette mesure. Les seules lignes/branches non couvertes sur hôte x86_64 sont les **chemins 32 bits** (`encode_ulong`/`encode_time_t` avec `size = 4`, `fits_ulong`/`fits_time_t`, les validations `CreateSpec` et leurs fermetures d'erreur dans `src/lib.rs`/`src/api.rs`) : non exécutables sur un hôte 64 bits, cette exclusion est approuvée ; ces chemins seront couverts sur armhf par les tests multi-arch (P62, `run-tests.sh` + QEMU). Les modules `#[cfg(test)]` sont exclus de la métrique de production, conformément à `STRATEGIE_TESTS.md` §2.
- **Conséquences :** le rapport de couverture de référence inclut les branches et passe par nightly ; aucune autre exclusion de couverture n'est acceptée sans une entrée ADR dédiée.

## ADR-010 — Mutants équivalents documentés (audit, 2026-10-31)

- **Contexte :** campagne `cargo mutants` 27.1.0 après les correctifs d'audit : 129 mutants, 122 tués, 5 non viables, **2 survivants**. `STRATEGIE_TESTS.md` §3 exige que tout survivant soit tué ou documenté comme équivalent avec preuve.
- **Décision :** les 2 survivants sont déclarés **équivalents**, avec preuve :
  1. `src/lib.rs` `if pad > 0` → `if pad >= 0` dans `write_fixed_str` : quand `pad == 0`, le corps muté appelle `write_bytes(&vec![0u8; 0])`, soit `write_all(&[])` (toujours `Ok`) puis `pos += 0` — strictement identique à ne rien exécuter. Aucun effet observable.
  2. `src/lib.rs` `2 * ULONG_SIZE` → `2 + ULONG_SIZE` dans `skeleton_len` (rra_def) : la ligne suivante est `align_up(pos, DOUBLE_ALIGN)` ; la différence (6 octets sur 64 bits, 2 sur 32 bits) est toujours absorbée par cet alignement (ex. 64 bits : `align_up(268,8)+16 = 288` et `align_up(align_up(268,8)+10, 8) = 288`). Le total calculé est identique sur les deux cibles.
- **Conséquences :** score de mutation effectif 122/124 mutants éligibles non équivalents = 100 % ; les 2 équivalents et les 5 non viables sont comptabilisés séparément dans le rapport, conformément à `STRATEGIE_TESTS.md` §3.
- **Voir aussi :** ADR-012 n°3 documente la même preuve d'équivalence (mutant `2 * ULONG_SIZE` → `2 + ULONG_SIZE` absorbé par l'alignement) pour une seconde occurrence du pattern, dans `RraDef::ENCODED_LEN`.

## ADR-011 — `#[allow(dead_code)]` temporaire sur le module `format` (P30, 2026-11-01)

- **Contexte :** P30 livre le côté lecture du format (AlignedReader, `read_magic`, `decode_ulong`/`decode_time_t`, `read_from`/`decode` des structures) avec ses tests aller-retour, mais ce code n'est appelé par aucune production qu'en P40 (lecture/validation d'un fichier RRD). `cargo clippy --all-targets -- -D warnings` le signalerait `dead_code` (RULES.md §2 interdit tout `allow(dead_code)` sans validation explicite).
- **Décision :** un `#[allow(dead_code)]` **ciblé sur la déclaration `mod format;`** dans `src/lib.rs` est accepté pour P30..P39, avec ce commentaire et cet ADR. Il devra être retiré en P40 dès que la lecture de fichier sera branchée en production (voir ADR-013). Aucun autre `allow(dead_code)` n'est autorisé dans le crate.
- **Conséquences :** le code de lecture reste du code de production couvert par les tests unitaires (la métrique exclut seulement les modules `#[cfg(test)]`, pas celui-ci) ; le lint est simplement suspendu sur ce module jusqu'à P40.

## ADR-012 — Mutants équivalents de P30 et extension des exclusions 32 bits (P30, 2026-11-01)

- **Contexte :** campagne `cargo mutants` 27.1.0 après P30 : 247 mutants, 213 tués, 31 non viables, **3 survivants**. `STRATEGIE_TESTS.md` §3 exige que tout survivant soit tué ou documenté comme équivalent avec preuve. Couverture (nightly, `--branch --all-targets`) : seules lignes/branches non couvertes sur hôte x86_64 = chemins 32 bits, comme ADR-009.
- **Décision :** les 3 survivants sont déclarés **équivalents**, avec preuve :
  1. `src/format.rs` `AlignedReader::read_time_t` : `replace << with >>` et `replace >> with <<` sur `((acc << shift) as i64) >> shift`. Sur hôte 64 bits, `read_time_t` lit exactement `TIME_T_SIZE = 8` octets, donc `shift = 64 - 8*8 = 0` et `x << 0 == x >> 0 == x` : les deux mutations laissent l'expression inchangée, aucun effet observable. Sur 32 bits (`shift = 32`) la mutation produirait un résultat faux ; ce chemin est couvert par les tests multi-arch armhf (P62, ADR-009) et par les tests unitaires de `decode_time_t` avec `len = 4`, qui tuent les mutants équivalents de la fonction générique.
  2. `src/format.rs` `RraDef::ENCODED_LEN` : `2 * ULONG_SIZE` → `2 + ULONG_SIZE`. La différence est toujours absorbée par le `align_up(..., DOUBLE_ALIGN)` englobant : 64 bits `align_up(24+16,8)=40` vs `align_up(24+10,8)=40` ; 32 bits `align_up(20+8,8)=32` vs `align_up(20+6,8)=32`. Total identique sur les deux cibles (même preuve que ADR-010 n°2, qui concernait l'ancien `skeleton_len`).
  - Extension ADR-009 (caduque depuis ADR-013) : les chemins 32 bits de `src/format.rs` (fermetures d'erreur `ok_or_else` de `write_ulong`/`write_time_t`, branches d'échec des `usize::try_from(...).ok()?` dans `compute_layout`) étaient exclus du rapport x86_64 ; ils sont désormais mesurés sur le proxy 32 bits (i686/armhf).
- **Conséquences :** score de mutation effectif P30 = 213 tués / 213 mutants éligibles non équivalents = 100 % ; 3 équivalents et 31 non viables comptabilisés séparément, conformément à `STRATEGIE_TESTS.md` §3.

## ADR-013 — Métrique de couverture de référence : combinée multi-largeurs (P30, 2026-11-01)

- **Contexte :** ADR-009 excluait du rapport x86_64 les chemins 32 bits (non exécutables sur hôte 64 bits). En mesurant la couverture aussi sur un proxy 32 bits, ces chemins sont réellement exécutés et couverts : le combiné x86_64 + i686 atteint **100 % de lignes et 100 % de branches** sur le code de production, sans aucune exclusion.
- **Décision :** la métrique de couverture de référence est le **lcov combiné** (max par ligne/branche) des runs x86_64 et 32 bits, produit par `scripts/generate-reports.sh` (run `cargo +nightly llvm-cov --branch --all-targets` sur l'hôte, puis `--target i686-unknown-linux-gnu`, merge via `scripts/merge-lcov.awk` → `reports/coverage/lcov.info`). Le rapport HTML reste généré sur x86_64 (`reports/coverage/html/`). **i686 n'est pas une cible supportée (ADR-007)** : c'est un proxy de mesure local qui couvre les mêmes lignes que armhf (seul `align_of::<f64>()` diffère, 4 vs 8, sans effet sur les lignes couvertes) ; en CI, le job docker armhf (P62) publiera son lcov pour un combiné à trois cibles. La couverture de branches reste mesurée sur nightly (règle conservée d'ADR-009). ADR-009 est remplacé par le présent ADR ; ADR-011 (`allow(dead_code)` sur `mod format`) reste à retirer en P40.
- **Conséquences :** `STRATEGIE_TESTS.md` §2/§4 mis à jour (procédure combinée) ; le seuil exigé reste 100 % lignes/régions/branches, désormais atteint sans exclusion sur le combiné. Les modules `#[cfg(test)]` restent exclus de la métrique de production.

## ADR-014 — Écriture minimale : faits oracle affinés en P31 (P31, 2026-11-01)

- **Contexte :** P31 branche `write_skeleton` sur `RrdFile::write_to` (`src/format.rs`). La comparaison octet à octet avec l'oracle `rrdtool create --step 10 --start 0 DS:value:GAUGE:600:U:U RRA:AVERAGE:0.5:1:10` (x86_64 hôte et armhf via docker) affine le modèle de format :
  1. `ds_def.par[0]` (heartbeat) est un **`unsigned long` natif**, pas un double (`rrdtool info` affiche `minimal_heartbeat = 600`, pas le pattern binaire de `600.0`) ; l'union `unival` occupe **8 octets** même quand l'ulong fait 4 (padding explicite après le heartbeat, sinon le layout 32 bits diverge de `ENCODED_LEN`).
  2. Les valeurs « inconnues » utilisent le NaN **`0xFFF8_0000_0000_0000`** (quiet NaN négatif), pas `f64::NAN` (`0x7FF8_...`) : bornes min/max `U`, `pdp_prep` value, `cdp_prep` value et toute la section data.
  3. `pdp_prep.scratch` : index 0 = `unknown_sec` (affiché comme entier), index 1 = `value` (double). État initial `create` : `last_ds = "U"`, `scratch[0] = 0`, `scratch[1] = NaN`.
  4. `cdp_prep.scratch[0]` = value = NaN à l'initialisation.
  5. La **section data n'est pas double-alignée** sur armhf (`header_size = 556`, `556 % 8 == 4`) : les doubles sont écrits dos à dos, alignement `ulong` seulement. Sur x86_64 aucun changement (tout est déjà multiple de 8).
  6. `rra_ptr.cur_row` est **aléatoire** chez l'oracle (`rand() % rows`) ; `last_up` vaut « maintenant » même avec `--start 0`. Nous écrivons `cur_row = 0` et `last_up = spec.start` : déterministes et acceptés par l'oracle.
- **Décision :** le writer adopte ces faits (constante `NAN_UNKNOWN`, heartbeat en ulong natif + padding union, ordre scratch pdp_prep, data ulong-alignée). Le fichier produit est **byte-identique à l'oracle** sauf `last_up` et `cur_row` (choix déterministes documentés ici).
- **Conséquences :** tests d'intégration P31 (`rrdtool info`/`dump` + rejet de fichier tronqué) verts sur x86_64, i686 et armhf (docker) ; couverture combinée 100 % lignes/branches de production ; mutation 229 tués / 3 équivalents (ADR-012) / 34 non viables. `run-tests.sh` persiste désormais `RUSTUP_HOME`/`CARGO_HOME` dans le volume `target` : le job CI arm/v7 échouait auparavant en timeout parce que la toolchain cross était retéléchargée à chaque run sous QEMU.

## ADR-015 — Limite maximale de taille de fichier : 1 GiB (P34, 2026-11-01)

- **Contexte :** P34 sécurise `create`. Sur cibles 64 bits, les seuls checks d'overflow u64 (`rows * ds_cnt * 8`) laissent passer des specs produisant des fichiers de plusieurs exaoctets (ex. `rows = u64::MAX/8`), que le système de fichiers refusera tardivement avec une erreur peu structurée. Un garde-fou explicite évite les tentatives d'allocation/écriture absurdes.
- **Décision :** `MAX_FILE_SIZE = 1 GiB` (`1 << 30`), constante publique de l'API. `CreateSpec::validate` calcule la taille totale via `compute_layout` (arithmétique checkée) et rejette avec `Error::InvalidSpec` si `total_len > MAX_FILE_SIZE`. Le plus grand profil RPi-Monitor (INVENTAIRE_P00.md §3) fait ~70 KiB de données : 1 GiB laisse quatre ordres de grandeur de marge.
- **Conséquences :** les specs absurdes sont rejetées avant tout accès au système de fichiers ; aucun changement de comportement pour les profils réels. Le chemin `compute_layout → None` dans `validate` est couvert sur le proxy 32 bits (i686) par `rows_at_native_max_overflows_layout_on_32_bit` (total ~34 GiB > `u32::MAX`).

## ADR-016 — Mutant équivalent de P42 : `delete match arm "U"` dans `compute_pdp` (P42, 2026-11-02)

- **Contexte :** campagne `cargo mutants` 27.1.0 après P42 : 287 mutants, 246 tués, 37 non viables, **4 survivants**. Trois sont les équivalents déjà documentés (ADR-012 n°1 et n°2 dans `src/format.rs`). Le quatrième est `src/pdp.rs:74:21: delete match arm "U"` dans `compute_pdp` : supprimer le bras `"U" => f64::NAN` du match sur `pdp.last_ds` pour `DERIVE`.
- **Décision :** ce mutant est déclaré **équivalent**, avec preuve : sans le bras `"U"`, la valeur `"U"` tombe dans le bras `_` qui fait `pdp.last_ds.parse::<f64>()` ; `"U".parse::<f64>()` retourne `Err`, donc le bras `Err(_) => f64::NAN` produit exactement `f64::NAN`, identique au bras supprimé. Aucun effet observable sur le contrat testé (les tests `derive_first_update_is_unknown_no_previous` et `derive_after_unknown_is_unknown_again` passent avec et sans le bras).
- **Conséquences :** score de mutation effectif P42 = 246 tués / 246 mutants éligibles non équivalents = 100 % ; 4 équivalents (3 ADR-012 + 1 ADR-016) et 37 non viables comptabilisés séparément, conformément à `STRATEGIE_TESTS.md` §3.

## ADR-017 — Mutant équivalent de P45 : `replace + with -` sur `live_head_off + TIME_T_SIZE` dans `apply_plan_to_bytes` (P45, 2026-11-03)

- **Contexte :** campagne `cargo mutants` 27.1.0 après P45 : 401 mutants, 356 tués, 40 non viables, **5 survivants**. Quatre sont les équivalents déjà documentés (ADR-012 n°1 et n°2 dans `src/format.rs`, ADR-016 dans `src/pdp.rs`). Le cinquième est `src/update.rs:185:42: replace + with -` dans `apply_plan_to_bytes` : `poke_ulong(buf, layout.live_head_off + format::TIME_T_SIZE, 0)` devient `layout.live_head_off - format::TIME_T_SIZE`.
- **Décision :** ce mutant est déclaré **équivalent**, avec preuve : `live_head_off = align_up(rra_def_off + rra_cnt * RraDef::ENCODED_LEN, LiveHead::ALIGN)` et `RraDef::ENCODED_LEN` se termine par `PAR_COUNT * DOUBLE_SIZE` (les 10 doubles `par[0..10]`, ADR-014). Donc `live_head_off - TIME_T_SIZE` désigne exactement le dernier double `par[9]` de la dernière `rra_def` sur 64 bits (`TIME_T_SIZE = 8` = `DOUBLE_SIZE`), et les 4 octets de poids fort de ce même `par[9]` sur 32 bits (`TIME_T_SIZE = 4`). Or `poke_ulong(..., 0)` écrit 8 (resp. 4) octets nuls, c'est-à-dire le pattern binaire de `+0.0` (resp. la moitié haute nulle de `+0.0`), et `par[9]` vaut déjà `0.0` depuis `create` (les `par[1..10]` non utilisés sont initialisés à `0.0`) et n'est jamais modifié ensuite (`apply_plan_to_bytes` ne touche que `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` et les lignes du ring). La mutation réécrit donc une valeur identique : aucun effet observable sur le contrat testé, sur les deux largeurs.
- **Conséquences :** score de mutation effectif P45 = 356 tués / 356 mutants éligibles non équivalents = 100 % ; 5 équivalents (3 ADR-012 + 1 ADR-016 + 1 ADR-017) et 40 non viables comptabilisés séparément, conformément à `STRATEGIE_TESTS.md` §3.

## ADR-018 — Stratégie d'intégrité d'`update` : échange atomique de l'image complète, fsync du temp avant rename, pas de fsync répertoire ni de verrou en V1 (P46, 2026-11-03)

- **Contexte :** P46 exige une stratégie définie et testée en cas d'échec pendant `update` : pas de fichier à moitié écrit, pas de pointeur avancé sans ses données correspondantes, limites en cas de coupure électrique documentées.
- **Décision :** `update` patche l'image complète en mémoire puis l'échange par un unique `rename` atomique (temp créé dans le même répertoire, `sync_all` avant le rename). Toute erreur avant le rename (lecture, validation, planification, création du temp, écriture, fsync, rename) laisse le fichier original intact, byte-identique et valide, et supprime le temp. Le chemin d'écriture est rendu injectable par phase (`write_bytes_atomic_with` + trait `SyncWrite`) pour les tests. Limites V1 documentées dans `docs/update-integrity.md` : pas de fsync du répertoire parent (une coupure électrique peut perdre le rename — le fichier reste complet, jamais partiel) ; pas de verrouillage fichier (dernier rename gagne en cas d'accès concurrents) ; un temp orphelin `.name.rrrdb-tmp-<pid>-<n>` peut rester après un crash brutal, sans effet sur le `.rrd`.
- **Conséquences :** 7 tests unitaires d'injection par phase (create/write/sync/rename + succès + reprise) et 6 tests d'intégration P46 (`tests/integration/p46_update_integrity.rs`, dont répertoire read-only réel et parité de rejet avec l'oracle `rrdtool`) ; garantie documentée dans `docs/update-integrity.md` et dans la doc de `rrrdb::update`.

## ADR-019 — Mutant équivalent de P46 : `sync_all` de `SyncWrite for File` remplacé par `Ok(())` (P46, 2026-11-03)

- **Contexte :** campagne `cargo mutants` 27.1.0 après P46 : 404 mutants, 358 tués, 40 non viables, **6 survivants**. Cinq sont les équivalents déjà documentés (ADR-012 n°1 ×2, ADR-012 n°2, ADR-016, ADR-017). Le sixième est `src/update.rs:247:9` : le corps de `<impl SyncWrite for std::fs::File>::sync_all` remplacé par `Ok(())`, c'est-à-dire que le `fsync` n'est plus émis.
- **Décision :** ce mutant est déclaré **équivalent (indécidable)**, avec preuve : la mutation ne change que l'émission de l'appel système `fsync` ; tous les comportements observables par la suite de tests (valeurs de retour, octets écrits, propagation d'erreurs, renommage) sont strictement identiques, car `File::sync_all` réussit dans l'environnement de test et `Ok(())` a la même valeur observée. La garantie de durabilité contre la coupure électrique est documentée (`docs/update-integrity.md`) mais ne peut pas être assertée par un test automatisé portable.
- **Conséquences :** score de mutation effectif P46 = 358 tués / 358 mutants éligibles non équivalents = 100 % ; 6 équivalents (ADR-012 ×2, ADR-016, ADR-017, ADR-019) et 40 non viables comptabilisés séparément, conformément à `STRATEGIE_TESTS.md` §3.

## ADR-020 — Alignement du moteur d'update sur l'oracle RRDtool 1.11.0 (P50, 2026-11-05)

- **Contexte :** le sondage P50 a révélé des divergences réelles entre notre moteur d'update et l'oracle `rrdtool` 1.11.0 (source `oetiker/rrdtool-1.x`, `rrd_update.c`) : alignement relatif vs absolu des pas PDP, indexation `cdp_prep` DS-major vs RRA-major, layout des scratch CDP (`CDP_unkn_pdp_cnt` en `u_cnt` à l'index 1, pas 2), encodage `u_cnt` en bits de natif + padding, initialisation au `create` (`pdp_unkn_sec = last_up % step`, `cdp_unkn_pdp_cnt` par RRA), bornes min/max vérifiées sur le taux et non la valeur, sémantique d'écriture anneau (`rra_step_cnt` plafonné à `row_cnt`, `cur_row` avancé avant écriture, première ligne = `CDP_primary_val`).
- **Décision :** le moteur est réécrit pour suivre l'oracle branche par branche (`calculate_elapsed_steps`, JKammler split, `process_pdp_st`, `simple_update`, `update_all_cdp_prep`/`update_cdp`/`initialize_cdp_val`/`initialize_carry_over`/`calculate_cdp_val`, `reset_cdp`/`update_aberrant_cdps` pour `pdp_cnt == 1`, `write_to_rras`). Les `u_cnt` (`PDP_unkn_sec_cnt`, `CDP_unkn_pdp_cnt`) sont écrits comme un natif non signé + padding à 8 octets. La suite différentielle systématique `tests/integration/p50_differential.rs` (14 scénarios : profils, premières mises à jour, multi-DS, U, heartbeat/min/max/frontières, multi-RRA + rotation + saut temporel, entrées invalides, fichier existant) compare `rrdtool info` (normalisé : `filename`, `cur_row`) et `rrdtool fetch` à chaque résolution d'RRA : **toutes identiques**.
- **Conséquences :** `docs/differential-tests.md` documente le protocole et les différences acceptées restantes (`cur_row` aléatoire oracle vs 0 — ADR-014, `create` sur fichier existant — ADR-005, `Timestamp::Now` en secondes entières). Les tests P42–P45 sont réécrits sur la nouvelle API publique. `classify_pdp` suit `compute_pdp_new` (strtod sur `last_ds` : une chaîne illisible vaut 0.0, pas unknown ; le variant `UnparseableLastDs` est supprimé).

## ADR-021 — Mutants équivalents et timeouts de la campagne P50 (P50, 2026-11-05)

- **Contexte :** campagne `cargo mutants` après réécriture du moteur d'update sur l'oracle 1.11.0 (ADR-020) : 638 mutants. Les 5 mutants de `src/pdp.rs` (exposant `E` de `strtod_prefix`, `mrhb < interval` à la limite heartbeat ×2, `rate = pdp_new / interval`, `interval > mrhb` dans `process_pdp_st`) et le mutant `occu_pdp_st > proc_pdp_st` de `src/time_seq.rs` sont **tués** par les tests ajoutés en P50 (`strtod_prefix("1.5E3")`, DERIVE à `interval == heartbeat`, bornes sur le taux DERIVE, `process_pdp_st` à la limite heartbeat, `pre_int`/`post_int` sans frontière franchie). Restent :
- **Équivalents déclarés (indécidables), avec preuve :**
  1. `src/lib.rs:254` `ds_cnt * rra_cnt` → `+`/`/` : la valeur n'alimente que `Vec::with_capacity` ; la longueur réelle du vecteur est fixée par la boucle `push`, donc aucun octet ni champ observable ne change.
  2. `src/format.rs:433` `<<`/`>>` de `read_time_t` → inversés : sur la cible de mutation x86_64, `TIME_T_SIZE == 8` donc `shift == 0` et les deux décalages sont l'identité ; le chemin 32 bits (`shift == 32`) est couvert par le run de couverture i686 (ADR-013).
  3. `src/format.rs:674` `2 * ULONG_SIZE` → `+` dans `ENCODED_LEN` de `RraDef` : `align_up(align_up(x, a) + k, a)` vaut `align_up(x, a) + align_up(k, a)` ; `2*ULONG_SIZE` et `2+ULONG_SIZE` s'arrondissent au même multiple de `ULONG_ALIGN` (16 sur 64 bits, 8 sur 32 bits) → même constante.
  4. `src/rra.rs:84`, `src/rra.rs:93`, `src/rra.rs:145`, `src/rra.rs:152` comparaisons `>`/`<` des branches MAX/MIN de `initialize_cdp_val`/`calculate_cdp_val` → `>=`/`<=` : quand les deux opérandes sont égaux, les deux bras du ternaire rendent la même valeur → indiscernable.
  5. `src/rra.rs:220` `elapsed_pdp_st > 2` → `>=` dans `set_bulk_values` : à `elapsed_pdp_st == 2`, la branche `reset_cdp` (primary = secondary = pdp_temp) et la branche `update_aberrant_cdps` (primary = pdp_temp, secondary = pdp_temp car elapsed == 2) produisent le même état.
  6. `src/update.rs:183` `pn.is_nan() || interval <= 0.0` → `&&` : `interval = elapsed > 0` est un invariant de `resolve_update_time`, donc le second opérande est toujours faux ; si `pn` est NaN, le bras `else` calcule `NaN * sec / interval = NaN`, identique au bras `NaN`.
  7. `src/update.rs:311` `live_head_off + TIME_T_SIZE` → `-` : le mutant écrit des zéros 8 octets avant `live_head` (dernier `par[9]` du dernier `rra_def`, déjà nul au create) et laisse `last_up_usec` à sa valeur de create (0) → octets identiques.
  8. `src/update.rs:384` `sync_all` → `Ok(())` : déjà documenté ADR-019.
- **Timeouts (3)** : `i += 1` → `i *= 1` dans `strtod_prefix` (`src/pdp.rs:53`, `src/pdp.rs:61`, `src/pdp.rs:82`) : boucle infinie, tuée par le timeout de 20 s de cargo-mutants — comptabilisée comme « caught by timeout ».
- **Conséquences :** score de mutation effectif P50 = mutants tués (y compris timeouts) / mutants éligibles non équivalents = 100 % ; les 8 équivalents ci-dessus (dont ADR-019) sont documentés ici, conformément à `STRATEGIE_TESTS.md` §3.

## ADR-022 — Liberté d'API avant première livraison : les changements cassants sont permis (P63, 2026-12-05)

- **Contexte :** l'audit P60 avait parké deux améliorations d'API en « V2 » parce qu'elles cassent la compatibilité (CA-3/F3 : réduire la surface publique en rendant les modules moteur `pub(crate)` ; CA-4/F4 : scinder `Error::InvalidSpec` en entrée appelant vs invariant interne). Le crate n'a encore fait l'objet d'aucune livraison (pas de release, pas de publication, version 0.1.0, aucun consommateur externe à l'exception des tests du dépôt). La contrainte de compatibilité semver ne s'applique donc pas encore.
- **Décision :** tant que le crate n'est pas livré, les changements cassants d'API sont autorisés et ne doivent pas être parkés « pour V2 » pour des raisons de compatibilité. CA-3 et CA-4 rejoignent la vague de remédiation courante (voir `docs/audit-actions.md`). La borne reste la première livraison/publlication : à partir de ce moment, ADR-008 et la politique semver s'appliquent et tout changement cassant nécessitera une décision explicite.
- **Conséquences :** `docs/audit-actions.md` met à jour la stratégie (CA-3/CA-4 en vague 2, plus de vague « V2 ») ; les tests d'intégration qui importent des ré-exports internes devront être ajustés avec CA-3 ; aucun impact sur le format de fichier ni sur la compatibilité binaire avec `javascriptrrd`/`rrdtool` (ADR-001/002 inchangés).

## ADR-023 — `cur_row` aléatoire en release, déterministe en test (P64 A17, 2026-12-05)

- **Contexte :** REQ-1 (audit P64) exige l'indistinguabilité octet brut avec l'oracle : `rrdtool create` tire `rra_ptr.cur_row = rand() % rows` au hasard pour chaque RRA (rrd_create.c), tandis que le crate écrivait systématiquement `cur_row = 0` (ADR-014 item 6) — le dernier discriminateur systématique entre les deux fichiers. L'injection de dépendance permet de garder les tests déterministes tout en adoptant le comportement aléatoire en release.
- **Décision :** `create(spec)` tire un `cur_row` pseudo-aléatoire dans `[0, rows)` par RRA via `draw_cur_rows` (std-only, ADR-008 : `RandomState` + pid + horloge + compteur, zéro dépendance externe), puis délègue à `create_inner(spec, cur_rows)`. `create_with_cur_row(spec, cur_rows)` est la variante publique déterministe pour les tests : elle valide que `cur_rows.len() == archives.len()` et que chaque entrée `< rows`, puis délègue au même `create_inner`. `build_image` reçoit désormais les `cur_rows` en paramètre. **Révise ADR-014 item 6** : le fichier produit n'est plus « déterministe avec cur_row = 0 », il est « aléatoire comme l'oracle en release, déterministe sur demande en test ». La validation du spec a lieu **avant** le tirage (un `rows = 0` invalide ne doit jamais atteindre le `% rows`).
- **Conséquences :** les tests unitaires et d'intégration qui assertent des positions absolues dans l'anneau utilisent `create_with_cur_row(..., &[0, ...])` (helper `create_det` dans les fichiers de test concernés) ; les tests différentiels P50 et le test P51 continuent de normaliser `cur_row` (les valeurs aléatoires diffèrent entre oracle et crate, mais la distribution est identique — plus aucun discriminateur systématique). Couverture et mutation seront régénérées après la vague 2 complète (`./scripts/generate-reports.sh`).

## ADR-024 — Écriture atomique unique partagée par `create` et `update`, fsync avant rename dans les deux chemins (P64 A1, 2026-12-05)

- **Contexte :** l'audit P60 (CA-1/F1) a constaté que la logique d'écriture atomique était dupliquée entre `create` (`write_image_atomic` dans `src/lib.rs`, qui dupliquait aussi le calcul du nom de fichier temporaire) et `update` (`write_bytes_atomic[_with]` dans `src/update.rs`), et que `create` ne faisait pas de fsync avant le rename — ADR-018 ne scopait cette garantie qu'à `update`. D3 (voir `docs/audit-actions.md` §3) : étendre la garantie fsync à `create` (recommandation retenue).
- **Décision :** toute la mécanique d'écriture atomique est extraite dans un module privé partagé `src/atomic.rs` (`pub(crate)`) : trait `SyncWrite`, ouvreur réel `open_tmp_file`, `temp_path_for`, cœur générique `write_atomic_with(path, open_tmp, write)` (temp → open → closure d'écriture → `sync_all` → rename → cleanup du temp en cas d'erreur), et wrappers `write_bytes_atomic[_with]`. `update` écrit ses octets via `write_bytes_atomic` ; `create` écrit son image via `write_image_atomic`, qui délègue à `write_atomic_with` avec la closure `write_image_to` — **`create` bénéficie donc désormais du fsync du temp avant le rename**, exactement comme `update`. Le sink de test à injection de faute (`InjectSink`/`open_real_then_inject`) est partagé via `atomic::testkit` (`#[cfg(test)] pub(crate)`) au lieu d'être recopié par module. **Étend ADR-018** : le fsync avant rename s'applique aux deux chemins d'écriture. Aucun changement de comportement observable sur le format de fichier.
- **Conséquences :** `src/update.rs` et `src/lib.rs` n'ont plus de logique temp/rename propre ; les tests P46 d'injection de faute (create/write/sync/rename) continuent de passer sans changement de signature, plus deux nouveaux tests couvrent le chemin image de `create` (échec fsync injecté → aucun fichier ni temp ; succès via sink injecté → fichier valide). `docs/update-integrity.md` précise que `create` partage le même helper fsync + rename. Couverture et mutation régénérées après la vague 2 complète.

## ADR-025 — Parser `last_ds` de l'oracle : scan du premier run de chiffres, pas `strtod` (P64 A4, 2026-12-05)

- **Contexte :** CA-6/F6 supposait que l'oracle parse `last_ds` avec `strtod` C (`inf`/`nan`/hexa acceptés, chaîne illisible → 0.0, voir ADR-020). Une sonde empirique (P64 A4, ~40 cas avec `last_ds` injecté octet par octet dans un fichier créé par `rrdtool`, puis consommé par `rrdtool update`) réfute cette hypothèse : le parser de l'oracle lit le **premier run de chiffres ASCII** comme entier non signé (`x42`→42, `.5`→5, `1.5`→1, `0x1p3`→0, `nan(123)`→123) et retourne **NaN** pour toute chaîne sans chiffre (`inf`, `nan`, `abc`, vide) ou avec un `-` avant le premier chiffre (`-42`→NaN — bien que le CLI accepte `-42` comme valeur d'update et la stocke telle quelle dans `last_ds`). Conséquence prouvée : un fichier oracle avec `last_ds = "-42"` rend le prochain update DERIVE unknown. Par ailleurs, les points d'entrée `rrd_update`/`RRDs::update` rejettent toute valeur non entière (`not a simple signed integer`), donc l'oracle ne produit lui-même que `"U"` ou des entiers (éventuellement négatifs) dans `last_ds`.
- **Décision :** `strtod_prefix` (`src/pdp.rs`) implémente exactement ce parser prouvé : scan du premier chiffre ASCII (tout autre octet sauté, sauf `-` avant le premier chiffre → NaN), accumulation f64 du run de chiffres, NaN si aucun chiffre. **Révise ADR-020** sur ce point ("chaîne illisible vaut 0.0" → NaN). Ainsi, les fichiers écrits par le crate — dont `last_ds` peut contenir `inf`/`NaN`/`-42`/`1.5` via l'API typée `UpdateValue::Value(f64)` — sont interprétés à l'identique par l'oracle et par le crate. Aucun support hexa/exposant/fraction, puisque l'oracle n'en a pas.
- **Conséquences :** table de tests unitaires de `strtod_prefix` réécrite sur les cas sondés ; `unknown.rs` documente que `last_ds` sans chiffre ou avec `-` initial → PDP unknown ; tests différentiels `derive_negative_value_then_update_matches_oracle` et `derive_seeded_foreign_last_ds_matches_oracle` (vérifié : ils échouent sans le fix, `NaN != 10` côté fetch) ; `docs/differential-tests.md` documente le parser. Couverture et mutation régénérées après la vague 2 complète.

## ADR-026 — Politique des gardes d'états impossibles (P64 A6, 2026-12-07)

- **Contexte :** le second pass de l'audit P60 (F10, CA-11) a relevé 7 groupes de gardes défensifs couvrant des états prouvablement impossibles en production (`pdp_step == 0`, horloge pré-epoch, `FixedStr::new("U")`, `interval <= 0.0` dans la split JKammler, 5 clamps `.max(0.0)` sur les slots `u_cnt`, `saturating_mul`). Les règles du projet (pas de chemins morts, discipline de mutation à 100 %) préfèrent que ces gardes soient exprimés comme invariants documentés ou `debug_assert!`, sans changement de comportement.
- **Décision :** politique à trois traitements, appliquée site par site (commit `1313797`) :
  1. **Invariant interne pur** (aucun chemin appelant ne peut l'enfreindre) → `debug_assert!` + commentaire. Appliqué à `interval <= 0.0` dans `plan_update` (`src/update.rs`) : `interval = resolved.elapsed as f64` avec `elapsed > 0` garanti par `resolve_update_time` ; l'ancien garde runtime était déjà un mutant équivalent (ADR-021 n°6).
  2. **Clamp prouvé redondant** → suppression. Les 5 `.max(0.0) as u64` sur les slots `u_cnt` (`src/pdp.rs` ×3, `src/rra.rs` ×2) : `read_unival_cnt` décode un `unsigned long` natif en `n as f64` (toujours ≥ 0, quels que soient les octets lus) et le cast Rust `f64 as u64` est saturant (négatifs/NaN → 0), donc `x.max(0.0) as u64 ≡ x as u64` pour **tout** `f64` — aucun changement de comportement, même sur fichier corrompu.
  3. **Garde légitime conservé, invariant documenté en commentaire** : validation d'entrée d'une fonction `pub` (`pdp_step == 0` dans `resolve_update_time`, gardé comme erreur structurée pour les appelants directs) ; horloge pré-epoch (`src/time_seq.rs`, `src/lib.rs` — possible sur hôte mal configuré, donc pas un état impossible) ; fallback `FixedStr::new("U")` (`src/format.rs` — `unwrap`/`expect` interdits en production, RULES.md §1) ; `saturating_mul` (`src/pdp.rs` — pas de branche, et ne sature pas dès que `step ≤ i64::MAX`, action A8).
- **Conséquences :** aucun changement de comportement sur les entrées atteignables : 405/405 tests inchangés, `cargo fmt --check` et `cargo clippy --all-targets -- -D warnings` verts. En build debug, le `debug_assert!` peut panquer sur un état que l'ancien code aurait traité silencieusement — mais cet état est inatteignable hors test. La prochaine campagne de mutants pourra produire un mutant équivalent « `debug_assert!` supprimé », à documenter lors du triage de fin de vague 2. Rapports couverture/mutation régénérés après la vague 2 complète (`./scripts/generate-reports.sh`).
