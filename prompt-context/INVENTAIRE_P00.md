# Inventaire de référence P00 — lecteur cible `javascriptrrd` et profils de fichiers RPi-Monitor 2.13

**Dépôt étudié :** RPi-Monitor 2.13 (lecteur embarqué `src/usr/share/rpimonitor/web/js/javascriptrrd`).
**Oracle de test :** paquet Debian `librrds-perl` (RRDtool version système) — utilisé uniquement dans les tests, jamais en production.

## 1. Chaîne de consommation des fichiers `.rrd`

- Le serveur web embarqué de RPi-Monitor sert les fichiers `.rrd` **bruts** (`SendFile`) depuis le répertoire de statistiques.
- Le navigateur lit ces fichiers via **`javascriptrrd`** (`web/js/javascriptrrd/rrdFile.js`) pour présenter les statistiques, sans génération de graphiques côté serveur.
- **Consommateur cible unique du crate : `javascriptrrd`, version embarquée dans RPi-Monitor 2.13.**

## 2. Ce que `javascriptrrd` lit dans un fichier `.rrd`

- Magic `RRD` (4 octets) + version (5 octets) : versions acceptées `0001`/`0003`/`0004`.
- `magic_float` = double `8.642135e+130`, lu à l'offset 12 (align 4) ou 16 (align 8) → détecte la taille des entiers natifs (32/64 bits) et l'endianness (little-endian Intel/ARM LE attendu).
- Fonctions de consolidation supportées : AVERAGE, MAXIMUM, MINIMUM, LAST (les profils RPi-Monitor n'utilisent que AVERAGE).
- Layout attendu :
  - header : `ds_cnt, rra_cnt, pdp_step (long), par[10] (double)` ;
  - `ds_def[ds_cnt]` = `ds_nam[20], dst[20], par[10]` ;
  - `rra_def[rra_cnt]` = `cf_nam[20], row_cnt (uint), pdp_cnt (uint), par[10]` ;
  - `live_head` = `last_up (time_t), last_up_usec (int)` ;
  - `pdp_prep[ds_cnt]` = `last_ds[30], scratch[10]` ;
  - `cdp_prep[ds_cnt*rra_cnt]` = `scratch[10]` ;
  - `rra_ptr[rra_cnt]` = `cur_row (uint)` ;
  - puis les données (ring buffers).
- Noms DS/DST lus comme chaînes C tronquées à 20 caractères (`getCStringAt(idx,20)`).

## 3. Profils de fichiers `.rrd` servis (templates embarqués)

- **Un seul DS par fichier** : chaque métrique a son propre `.rrd` (`stat/<name>.rrd`).
- `step` = délai de collecte du démon (défaut 10 s).
- **Types DS réellement utilisés :** `GAUGE` (82 occurrences), `DERIVE` (10 : network/rclone/tor/wlan). La documentation mentionne `GAUGE|COUNTER|DERIVE|ABSOLUTE|COMPUTE` comme valeurs possibles, mais COUNTER/ABSOLUTE/COMPUTE sont absents des templates embarqués.
- **heartbeat 600 s en dur** ; `min`/`max` = `U` par défaut (`dynamic.X.min=0` / `max=0` observés, ex. network.conf avec DERIVE).
- **RRA produites** (toutes `AVERAGE`, `xff` = 0.5) :

| RRA | steps | rows | couverture |
|---|---:|---:|---|
| 1 | 1 | 8640 | 1 jour, pas = step |
| 2 | 6 | 2880 | 2 jours, 1 min |
| 3 | 60 | 2016 | 2 semaines, 10 min |
| 4 | 180 | 1488 | 1 mois, 30 min |
| 5 | 360 | 8784 | 1 an, 1 h |

- Un fichier `empty.rrd` (DS `empty`, GAUGE, min/max `U`) sert de repli quand un fichier est absent.

## 4. Sémantique d'écriture attendue (contrat `create`/`update`)

- `create` : fichier initialisé à la taille finale prévue, données initialement inconnues (`U`), `last_up` = horodatage de départ.
- `update` : horodatage courant ou explicite ; valeur numérique ou `U` (inconnu, **pas zéro**) ; une valeur par DS.

## 5. Versions de référence à consigner

| Composant | Version |
|---|---|
| `javascriptrrd` (consommateur cible) | version embarquée dans RPi-Monitor 2.13 |
| RRDtool / librrd (oracle de test) | paquet Debian `librrds-perl`, version système — à figer lors des tests de compatibilité |
| Format RRD écrit | version `0003` (ADR-002) |

## 6. Cas encore inconnus / à caractériser

- Tolérance exacte de `javascriptrrd` aux valeurs inconnues (NaN) dans les rings et aux `last_up` atypiques.
- Comportement attendu quand le `step` du fichier diffère du pas de collecte courant.
- Valeurs extrêmes (`Inf`, `NaN`, notation scientifique) : l'API étant typée (ADR-008), décider quelles valeurs `f64` sont acceptées ou rejetées par validation.
- Types COUNTER/ABSOLUTE/COMPUTE documentés mais absents des templates embarqués → hors périmètre V1 sauf demande explicite (P22).
