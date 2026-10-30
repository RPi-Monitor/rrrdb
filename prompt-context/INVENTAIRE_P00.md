# Inventaire de référence P00 — appels RRD dans RPi-Monitor 2.13

**Dépôt étudié :** `/workspace/RPi-Monitor` (VERSION = 2.13)
**Dépendance RRD identifiée :** paquet Debian `librrds-perl` (install.sh ligne 467) — version RRDtool = version système, non figée par le dépôt.

## 1. Appels `RRDs::` — inventaire exhaustif

Un seul fichier appelle le module Perl `RRDs` : `src/usr/bin/rpimonitord` (`use RRDs;` ligne 604).

| Ligne | Appel | Contexte |
|---|---|---|
| 304 | `RRDs::create(...)` | sub `CreateRRD` (lignes 278-318) |
| 860 | `RRDs::update($file, "N:".$value)` | sub `Status` (lignes 857-865) |
| 863 | `RRDs::update($file, "N:U")` | sub `Status` |

Aucun autre appel `RRDs::` dans le dépôt (scripts, addons, cron, conf, docs). Les tests E2E Rust (`tests/rust-e2e/`) invoquent le binaire `rrdtool` **uniquement comme oracle de test** (`rrdtool info`), jamais en production.

## 2. Contrat `create` (sub `CreateRRD`, lignes 278-318)

```perl
my $current = time();
my $start = $current - 60;
unlink $filename;                       # fichier existant supprimé avant recréation
RRDs::create( "$filename",
              "--start", $start,
              "--step",  $this->{'daemon'}->{'delay'},   # défaut 10 (ligne 105)
              "DS:$name:$type:600:$min:$max",             # heartbeat 600 en dur
              "RRA:AVERAGE:0.5:1:8640",    # 1 jour,   pas = step
              "RRA:AVERAGE:0.5:6:2880",    # 2 jours,  1 min
              "RRA:AVERAGE:0.5:60:2016",   # 2 sem.,   10 min
              "RRA:AVERAGE:0.5:180:1488",  # 1 mois,   30 min
              "RRA:AVERAGE:0.5:360:8784"   # 1 an,     1 h
            );
```

- **Un seul DS par fichier** : chaque métrique a son propre `.rrd` (`stat/<name>.rrd`).
- `dynamic.X.name=a,b,c` (virgules) → un fichier par nom, chacun avec 1 DS (lignes 141-150).
- `dynamic.X.rrd=` vide (17 occurrences dans les templates) → pas de RRD créé (ligne 263 : `if (($next eq 'rrd') and $value)`).
- **Types DS réellement utilisés dans les templates embarqués :** `GAUGE` (82), `DERIVE` (10, network/rclone/tor/wlan). La doc (`22_extraction.rst:106`) mentionne `GAUGE|COUNTER|DERIVE|ABSOLUTE|COMPUTE` comme valeurs de config possibles.
- **min/max :** `U` par défaut ; `dynamic.X.min=0` / `dynamic.X.max=0` observés (ex. network.conf : DERIVE avec max=0 ou min=0).
- `empty.rrd` (DS `empty`, GAUGE, U, U) recréé à **chaque démarrage** (ligne 121) et à la demande (ligne 460).
- `step` = `daemon.delay` (défaut 10 s, configurable ; doc : changer delay ⇒ supprimer les .rrd).

## 3. Contrat `update` (sub `Status`, lignes 857-865)

```perl
foreach my $name ( split(',',$_->{'name'}) ) {
  if ( looks_like_number( $this->{'dynamic'}->{$name} ) ) {
    RRDs::update("$datastore/stat/$name.rrd", "N:".$this->{'dynamic'}->{$name});
  } else {
    RRDs::update("$datastore/stat/$name.rrd", "N:U");
  }
}
```

- Horodatage toujours **`N`** (temps courant) ; une seule valeur par update (1 DS/fichier).
- Valeur non numérique (per `Scalar::Util::looks_like_number`) → **`N:U`** (unknown, pas zéro).
- `daemon.readonly=1` → aucun update (ligne 854).

## 4. Traitement d'erreur

- Aucun `eval`, aucun `RRDs::error()`, aucun `$SIG{__DIE__}` autour des appels `RRDs::create`/`update` : une erreur RRD fait `die` et remonte brutalement (tue le daemon si non intercepté ailleurs).
- `unlink $filename` avant `create` : politique de remplacement = suppression + recréation.

## 5. Consommateurs aval du fichier `.rrd`

- Le serveur web embarqué sert les fichiers `.rrd` **bruts** (`SendFile`, lignes 431-460 ; `empty.rrd` en repli si fichier absent).
- Lecture côté navigateur par `javascriptrrd` (`web/js/javascriptrrd/rrdFile.js`) :
  - magic `RRD` (4 octets) + version `0001`/`0003`/`0004` (5 octets) ;
  - `magic_float` = double `8.642135e+130` à l'offset 12 (align 4) ou 16 (align 8) → détecte int 32/64 bits, little-endian (Intel/ARM LE) ;
  - CF supportées : AVERAGE, MAXIMUM, MINIMUM, LAST (RPi-Monitor n'utilise que AVERAGE) ;
  - layout attendu : `ds_cnt, rra_cnt, pdp_step (long), par[10] (double)` ; `ds_def[ds_cnt]` = `ds_nam[20], dst[20], par[10]` ; `rra_def[rra_cnt]` = `cf_nam[20], row_cnt (uint), pdp_cnt (uint), par[10]` ; `live_head` = `last_up (time_t), last_up_usec (int)` ; `pdp_prep[ds_cnt]` = `last_ds[30], scratch[10]` ; `cdp_prep[ds_cnt*rra_cnt]` = `scratch[10]` ; `rra_ptr[rra_cnt]` = `cur_row (uint)` ; puis les données.
  - noms DS/DST tronqués à 20 caractères (`getCStringAt(idx,20)`).

## 6. Versions de référence à consigner

| Composant | Version |
|---|---|
| RPi-Monitor | 2.13 (dépôt local) |
| RRDtool / librrd | paquet Debian `librrds-perl`, version système (non figée par le dépôt) — à figer lors des tests de compatibilité |
| javascriptrrd | version embarquée dans RPi-Monitor 2.13 |

## 7. Cas encore inconnus / à caractériser

- Comportement exact de `RRDs::update` quand le fichier a été créé avec un `step` différent de `daemon.delay` courant (doc : supprimer les .rrd).
- Valeurs extrêmes passées à `looks_like_number` (`Inf`, `NaN`, notation scientifique) → `N:<valeur>` telle quelle ; comportement de RRDtool à caractériser (P22).
- Types COUNTER/ABSOLUTE/COMPUTE documentés mais absents des templates embarqués → hors périmètre V1 sauf demande explicite.
- Version exacte du format RRD écrite par la version cible de RRDtool (0003 vs 0004) à confirmer avec l'oracle en P02/P12.
