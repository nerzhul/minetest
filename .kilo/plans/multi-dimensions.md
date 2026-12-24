# Plan : support multi-dimensions (maps multiples) dans Luanti

> **OUT OF SCOPE for the approved Factuanti pack (audit 2026-12-24).** This design requires a
> protocol/client change (`TOCLIENT_SET_DIMENSION`, a dimension id per map), which violates the
> Factuanti non-negotiable constraint of an unmodified stock Luanti client and an unchanged network
> protocol (`factuanti-roadmap.md` §2). It is **not ranked** in
> `factuanti-roadmap.md` §5 and must not be implemented as part of F01–F25. Rocket v1
> explicitly excludes any true separate dimension (roadmap §6). Kept here only as a future design
> study. NOTE: this document is in French, contrary to `AGENTS.md` §1 (all repository content must
> be in English); translate before any implementation is authorized.

---

Document de travail consolidé issue de l'étude d'architecture (branche `master`, protocole 55).
Objectif : permettre à un monde d'héberger **plusieurs dimensions** avec **mapgens différents par
dimension**, une **téléportation des joueurs** entre dimensions, **une seule DB partagée**, des
**connexions DB uniques**, un **pool d'emerge partagé**, des **entités confinées** à leur dimension,
et une **compatibilité protocole préservée**.

---

## 1. État des lieux : pourquoi c'est monomap aujourd'hui

| Constat | Référence |
|---|---|
| `Server` possède un seul `ServerEnvironment *m_env` et un seul `EmergeManager` | `src/server.h:712,724` |
| `ServerEnvironment` possède un seul `ServerMap`, une liste de blocs actifs, les ABM, le gestionnaire d'objets actifs | `src/serverenvironment.h:375,381,391,409` |
| Tout est indexé par la position : `Map::m_sectors` (clé `v2s16`), objets statiques dans les `MapBlock`, clé DB = position packée | `src/map.h:286`, `src/mapblock.h:561`, `src/database/database.cpp:15-28` |
| Un seul `MapgenParams` global par monde (`map_meta.txt` + `world.mt`, figés après `makeMapgenParams()`) ; `initMapgens()` crée un mapgen par thread, **tous du même type** | `src/server.cpp:577-580`, `src/emerge.cpp:172-200`, `src/mapgen/mapgen.cpp:148` |
| Protocole : `TOCLIENT_BLOCKDATA` = `v3s16 position` + bloc ; aucun id de dimension nulle part | `src/network/networkprotocol.h:70-88` |
| Limite physique : `MAX_MAP_GENERATION_LIMIT = 31007` nœuds/axe, positions de blocs en `v3s16` | `src/constants.h:54`, `src/mapblock.h:580-588` |
| Téléportation actuelle : `ObjectRef::l_set_pos` → `PlayerSAO::setPos` = envoi du bloc cible + `SendMovePlayer`, **dans la même map** | `src/script/lua_api/l_object.cpp:151`, `src/server/player_sao.cpp:371-386` |
| Temps global broadcast ; en revanche sky/lumière/clouds/day-night override sont **déjà par joueur** | `src/environment.h:107`, `src/server.cpp:709`, `src/remoteplayer.h:153-160` |

## 2. Décisions structurantes (actées)

1. **Modèle « A' » : 1 `ServerEnvironment` par dimension + migration de `PlayerSAO` + reset client via UN nouvel opcode `TOCLIENT_SET_DIMENSION`.**
   Un client n'a qu'une dimension active à la fois → les paquets existants (`BLOCKDATA`, `ADDNODE`,
   objets…) restent **inchangés** : ils désignent implicitement la dimension courante du client.
   C'est ce qui rend la compat protocole quasi gratuite (vs l'option « id de dimension dans chaque
   paquet », écartée car elle impose de doubler les formats de parsing des deux côtés).
2. **Same-DB : toutes les dimensions dans la même `MapDatabase`.** La dimension entre dans la
   **clé** de bloc `(dim, pos)`, pas dans le payload sérialisé. Encodage par backend :
   - leveldb / redis / dummy (+ sqlite v1) : `dim` packée dans les **bits hauts du `s64`**
     (`getBlockAsInteger`, 36 bits utilisés sur 64 → 28 bits libres, `src/database/database.cpp:15-28`) ;
     **dim 0 = clé strictement identique à aujourd'hui → zéro migration** ;
   - sqlite (format v2 actuel, colonnes `x,y,z`) et postgresql : **colonne `dim` explicite** ajoutée
     à la PK, avec migration automatique à l'ouverture sur le pattern de détection de format existant
     (`checkColumn`, `src/database/database-sqlite3.cpp:254`) ; lignes existantes → `dim = 0`.
     Avantage ops : `DELETE WHERE dim = N`, DB lisible.
3. **Connexions uniques possédées par `Server`** : 1 `MapDatabase` (+ `dbase_ro` readonly),
   1 `MapDatabaseAccessor` **partagé** (mutex unique, `src/servermap.h:23-33`), 1 `PlayerDatabase`,
   1 `AuthDatabase` — ces deux dernières sont aujourd'hui ouvertes par `ServerEnvironment`
   (`src/serverenvironment.cpp:270-271`) et doivent être remontées d'un niveau. Chaque `ServerMap`
   reçoit `(accessor partagé, son dim)` au lieu de créer sa DB depuis `savedir`
   (`src/servermap.cpp:58-88`). Résultat : quel que soit le nombre de dimensions → 1 connexion map
   (+1 ro), 1 players, 1 auth, 1 modstorage. **Un seul `map.sqlite` à sauvegarder.**
4. **Pool de threads d'emerge partagé** (compute mutualisé) : 1 `EmergeManager`, file keyed
   `(dim, pos)`, sizing global (`num_emerge_threads`, auto-cap 4, `src/emerge.cpp:204-222`).
   Par thread : **cache lazy `Mapgen[dim]`** construit depuis les `MapgenParams` de la dimension —
   c'est ce qui rend possible le **mapgen différent par dimension** dans un pool unique.
5. **Entités confinées à leur dimension** : `ObjectRef:set_dimension` est **player-only**
   (précédent : section « Player-only » de `l_object.h`, `getplayersao()` erreur pour non-joueur).
   Pas de migration d'entités. Confinement structurel : objets actifs dans le `ActiveObjectMgr` de
   chaque env (`src/serverenvironment.h:381`), objets statiques sérialisés **dans les MapBlocks**
   (`src/mapblock.h:561`, `src/mapblock.cpp:136-167`) donc scopés par la clé DB `(dim, pos)`.
   Au switch joueur : **force-detach** des entités attachées au joueur (elles restent en dim
   d'origine) ; observers cross-dim filtrés.
6. **Mapgen par dimension** : `MapgenParams` par dim (type, seed, water_level, chunksize, flags,
   mapgen_limit, noise params, biome params — `src/mapgen/mapgen.h:111-135`) stockés dans un
   `map_meta.txt` **texte** par dim (ex. `world/dimensions/<name>/map_meta.txt`, réutilise
   `MapSettingsManager` qui prend un chemin, `src/servermap.cpp:61`) ; `BiomeGen` par dim ;
   spawn par dim (`src/server.cpp:4154`) ; seed par dim inclus dans le payload de
   `TOCLIENT_SET_DIMENSION` (aujourd'hui envoyé au login via `TOCLIENT_AUTH_ACCEPT`,
   `src/server.cpp:3172`).
7. **Compat protocole par nouveaux opcodes gâtés** : jamais de mutation d'un paquet existant
   (précédent : `TOCLIENT_MOVE_PLAYER_REL = 0x5d` à côté de `MOVE_PLAYER = 0x34`) ; gating sur
   `client->net_proto_version` (serveur) et `m_proto_ver` (client) ; legacy = dimension 0 ;
   opcodes inconnus ignorés sans déconnexion (`src/client/client.cpp:1053-1056`,
   `src/server.cpp:1360-1362`). Fenêtre supportée déjà 37..55
   (`src/network/networkprotocol.h:12-15`) ; bump 55 → 56. Leviers existants pour durcir :
   `protocol_version_min`, `strict_protocol_version_checking` (`src/server.cpp:4600-4608`).
8. **Feature flag** `enable_experimental_dimensions` (défaut `false`) sur les PR 6-8, retiré en
   PR 10 une fois stabilisé.

## 3. Architecture cible

```
Server
├── envs : map<dimension_t, ServerEnvironment*>          (1 env par dimension)
│   └── par env : ServerMap (RAM, clés v3s16 inchangées) + ActiveObjectMgr + ABM
│       + blocs actifs + temps propre + joueurs de la dim
├── MapDatabase UNIQUE (+ dbase_ro)  ── clés (dim, pos) ──> map.sqlite (toutes les dims)
├── MapDatabaseAccessor PARTAGÉ (mutex unique) ── utilisé par tous les ServerMap et l'emerge
├── PlayerDatabase / AuthDatabase UNIQUES (remontées depuis ServerEnvironment)
└── EmergeManager UNIQUE (pool partagé, num_emerge_threads global)
    ├── file (dim, pos) + limites (global + par peer, option cap par dim)
    ├── MapgenParams + EmergeParams par dimension
    └── par thread : cache lazy Mapgen[dim] (factory Mapgen::createMapgen existante)

Client : 1 dimension active à la fois
    TOCLIENT_SET_DIMENSION (dim, pos, pitch/yaw, epoch, seed)
        → purge blocs / meshes / drawlist / file mesh / minimap / objets connus / particules
        → force-move joueur + nouvelle dimension courante
    epoch par client : le serveur ignore les paquets en vol de l'ancienne dimension
```

En RAM, chaque dimension garde son propre `ServerMap` (clés `v3s16` inchangées, aucune collision :
ce sont des objets `Map` distincts). Seule la **clé DB** porte la dimension.

## 4. Points ouverts à trancher (RFC — PR 0)

| # | Sujet | Options | Recommandation |
|---|---|---|---|
| 1 | Registries biomes/ores/decorations/schematics (`EmergeManager`, `src/emerge.h`) | partagées ou par dim | **partagées** + filtrage par dim dans les callbacks (évite de ré-enregistrer les mods N fois) |
| 2 | VM mapgen Lua (`EmergeScripting` par thread, `src/emerge.cpp:648-665`) | init files partagés ou par dim ; signature `on_generated` | init partagés ; **`on_generated(minp, maxp, blockseed, dim)`** (dim porté par `BlockMakeData`) |
| 3 | Multithread emerge avec mapgens mixtes (bug « unfinished slice » #9357, `src/emerge.cpp:182-189`) | règle conservative pool-globale / fix #9357 d'abord / affinité par dim | **conservative** : multithread seulement si toutes les dims sont singlenode (ou fix #9357 en amont) |
| 4 | Modèle API Lua pour les positions (une position seule est ambiguë en multi-dim) | (a) argument `dim` explicite partout ; (b) contexte implicite « dim courante » + `core.get_current_dimension()` | **(b)** pour les callbacks + param `dim` optionnel sur les APIs de requête (`get_objects_inside_radius` `src/script/lua_api/l_env.cpp:660`, `get_node`…) |
| 5 | Règles d'attachement au switch joueur | refuser si attaché / auto-detach | refus si le joueur est attaché (`PlayerSAO::setPos` refuse déjà, `src/server/player_sao.cpp:373`) ; **force-detach des enfants** |
| 6 | Observers cross-dim (`set_observers`, `src/script/lua_api/l_object.cpp:1087`) | filtrer / refuser | filtrer silencieusement + log |
| 7 | Encodage DB sqlite | colonne `dim` (migration v2→v3) / bits hauts (zéro migration) | **colonne `dim`** pour sqlite/postgresql ; bits hauts pour leveldb/redis/dummy |
| 8 | UI de création de monde (mainmenu) | dans le scope initial ? | **hors scope** : dimensions déclarées dans `world.mt` (mods/admin), UI ultérieure |

## 5. Plan de PR

Principes : chaque PR est **mergeable seule**, compilable, testée, et **sans changement de
comportement pour les mondes existants** (la dimension 0 = le monde actuel, zéro migration de
données). Refactor avant feature, jamais mélangés dans une même PR. Nouveaux opcodes uniquement.

| PR | Titre | Contenu principal | Dépend de | Taille est. | Visible |
|---|---|---|---|---|---|
| 0 | **RFC & alignement** | Ce document + issue GitHub ; trancher les points de la section 4. Cf. débat existant luanti#4428 | — | — | — |
| 1 | **Socle `dimension_t`** | Type + `DIMENSION_DEFAULT = 0` ; champ `m_dimension` sur `RemotePlayer`/`PlayerSAO` ; persistance dans la sauvegarde joueur (défaut 0 pour les saves existantes) ; accesseurs | — | 300-500 l. | Aucun |
| 2 | **Couche DB dim-aware** | Interface `MapDatabase(dim, pos)` ; backends (sqlite v3 + colonne `dim` + migration auto, postgresql, leveldb/redis/dummy bits hauts) ; `MapDatabaseAccessor` ; `ServerMap` save/load/delete/list ; emerge `initMap` ; outil `--migrate` (`src/main.cpp:1331-1438`) ; localdb client (`src/client/client.cpp:982`) | PR 1 | 1-1,5k l. + unittests (backend dummy) | **Strictement identique** (tout en dim 0, clés inchangées) |
| 3 | **Server multi-env + connexions uniques** | `Server` : collection d'envs indexée par dim (1 aujourd'hui), `getEnv(dim)`, routage des opérations joueur, `AsyncRunStep`/`SendBlocks` sur la collection (`src/server.cpp:668-742`) ; `Server` possède 1 MapDatabase + 1 accessor partagé + 1 PlayerDB + 1 AuthDB (remontées de `src/serverenvironment.cpp:270-271`) ; `ServerMap` reçoit `(accessor, dim)` au lieu de créer sa DB (`src/servermap.cpp:58-88`) | PR 2 | 1-2k l. | Aucun (1 env) |
| 4 | **EmergeManager partagé multi-dim** ⭐ | File `(dim, pos)` + `BlockEmergeData`/callbacks avec dim (`src/emerge.h:68-82`) ; routing tâche→env (remplace `m_server->m_env` en dur, `src/emerge.cpp:683,:604`) ; **cache lazy `Mapgen[dim]` par thread** depuis `MapgenParams`/`EmergeParams` par dim ; `BlockMakeData.dim` ; limites de file | PR 3 | 800-1,5k l. | Aucun (1 dim). **PR clé : rend possible le mapgen par dimension** |
| 5 | **Client : reset de session map** | Machinery de purge (blocs, meshes, drawlist, file de mesh, minimap, objets connus, particules) extraite en méthode réutilisable + tests | — (parallélisable avec 2-4) | 300-600 l. | Aucun |
| 6 | **Protocole `TOCLIENT_SET_DIMENSION`** | Nouvel opcode `0x65` (bump LATEST 55→56, `src/network/networkprotocol.cpp:93`) ; format `(u16 dim, v3f pos, pitch/yaw, u32 epoch, u64 seed)` ; handler client (appelle PR 5 + force-move) ; envoi serveur **gated `net_proto_version >= 56`** ; epoch par client contre les paquets en vol (`GOTBLOCKS`/`PLAYERPOS`) | PR 5 | 400-800 l. | Derrière flag + commande de test ; **jamais envoyé aux clients legacy** |
| 7 | **Runtime multi-dim (vertical slice)** | Dimensions déclarées dans `world.mt` ; 1 env par dim pointant sur la DB partagée ; `MapSettingsManager` + `map_meta.txt` texte par dim ; step de tous les envs ; `SendTimeOfDay` **ciblé par env** (au lieu du broadcast `src/server.cpp:709`) ; `PlayerSAO::setDimension()` = `removePlayer`/`addPlayer` (`src/serverenvironment.h:141-142`) + repoint `m_env` (`src/server/serveractiveobject.h:260`) + reset `RemoteClient` (`m_blocks_sent` `src/server/clientiface.h:356`, `m_known_objects` `:292`) + `SET_DIMENSION` gated + `SendMovePlayer` + force-detach des enfants ; refus propre pour clients legacy ; spawn par dim | PR 3+4+6 | 1-2k l. | **Derrière flag : 2 dimensions + téléportation jouables** |
| 8 | **API Lua + docs** | `core.register_dimension(name, def)`, `core.get_dimensions()` ; `ObjectRef:set_dimension()`/`get_dimension()` **player-only** (`l_object.h/cpp`, à côté de `l_set_pos` `:151`) ; callbacks `on_dimension_enter/leave` ; `on_generated` avec dim ; `set/get_mapgen_setting` par dim ; `emerge_area`/`delete_area` par dim ; modèle de contexte de dimension (point RFC 4) ; `doc/lua_api.md` + commentaires `networkprotocol.h` | PR 7 | 500-1k l. + docs | Derrière flag |
| 9 | **Durcissement & acceptation** | Mod `dimensions` dans `games/devtest/mods/` (critère d'acceptation) ; unittests (`src/unittest/` : epoch, migration, keying DB, non-fuite entités, persistance static après reload) ; **benchmarks** : contention du mutex DB partagé, saturation du pool partagé avec mapgens mixtes, migration sqlite v2→v3 sur gros monde ; cas limites (déco pendant migration, mort/respawn en dim, forceload, particules/sons positionnels, rollback, observers cross-dim) ; note de release | toutes | variable | Flag toujours actif |
| 10 | **Retrait du feature flag** | Une fois la feature stable et documentée | PR 9 | faible | Feature active par défaut |

**Jalons** : après PR 3-4, toute l'infrastructure est en place sans risque (toujours monomap) ;
après PR 7, démo jouable (overworld v7 + dimension singlenode, téléportation par commande derrière
le flag) — moment de la revue de fond ; PR 5 est indépendante et parallélisable.

## 6. Risques et mitigations

| Risque | Impact | Mitigation |
|---|---|---|
| Contention du mutex unique de `MapDatabaseAccessor` (`src/servermap.h:25`) partagé par tous les threads d'emerge et envs | Goulot perf | Benchmark en PR 9 ; sqlite mode serialized/WAL ; lock partagé en plan B |
| Migration sqlite v2→v3 = réécriture de table (minutes sur gros monde) | Ops | Backup conseillé + log clair ; alternative « bits hauts » zéro migration (point RFC 7) |
| Oubli de la dim dans `--migrate` / `listAllLoadableBlocks` (`src/main.cpp:1331-1438`, `src/servermap.cpp:581-586`) | Perte de dimensions lors d'une migration de backend | Revue dédiée PR 2 + test de migration multi-dim |
| Collision du cache client localdb entre dimensions (`src/client/client.cpp:982`) | Blocs mélangés à l'affichage | Passer la dim courante du client dans les appels (PR 2) ; bonus : cache par dim persistant |
| Paquets en vol après un switch (`PLAYERPOS`, `GOTBLOCKS` de l'ancienne dim) | Désynchronisation | Epoch par client (PR 6) + reset `RemoteClient` (PR 7) |
| Coût de N envs steppés + instances Mapgen N_dims × N_threads | CPU/RAM | Cache lazy (PR 4) ; mesures en PR 9 |
| Multithread emerge avec mapgens mixtes (#9357) | Bugs de génération | Règle conservative pool-globale (point RFC 3) |
| APIs Lua recevant une position sans dim | Mods inutilisables en multi-dim | Modèle de contexte de dimension (point RFC 4) |
| Client legacy recevant `SET_DIMENSION` | Client désynchronisé silencieusement (opcodes inconnus ignorés) | Gating serveur strict + refus propre de `set_dimension` (jamais de kick silencieux) |

## 7. Alternatives écartées

- **« Id de dimension dans chaque paquet » (option A)** : compat protocole coûteuse (double parsing
  gated des deux côtés pour chaque paquet touché ; `handleCommand_BlockData` passe tout le reste du
  paquet au désérialiseur, `src/network/clientpackethandler.cpp:291-345`).
- **Multi-processus + proxy** (pattern BungeeCord) : zéro changement moteur mais proxy protocole
  (handshake SRP/auth) + synchronisation inventaires hors moteur à écrire et maintenir.
- **Régions dans la map unique (Y-stacking, cf. luanti#4428/#4503)** : pas de changement protocole
  mais espace borné à ±31007 nœuds/axe, pas d'isolation entités/ABM, un seul mapgen moteur.
  Reste utilisable **dès aujourd'hui en mod** (singlenode + `register_on_generated` + VoxelManip +
  `set_pos` + overrides sky/lumière/temps par joueur) comme solution transitoire.

## 8. Hors scope / suivi ultérieur

- Entités traversant les dimensions (les mods devront despawn/respawn manuellement :
  `remove` + `core.add_object` dans la dim cible).
- UI de création de monde multi-dimensions (mainmenu).
- Work-stealing dans le pool d'emerge (aujourd'hui assignation à la pousse via `getOptimalThread()`,
  `src/emerge.cpp:439-455`).
- Fix du bug #9357 (« unfinished slice ») — débloquerait le multithread pour tous les mapgens.
- Outil admin de suppression d'une dimension (`DELETE WHERE dim = N`).
- Extension de `set_dimension` aux entités (si un jour le besoin émerge).

## 9. Références code clés

- Server / env : `src/server.h:712,724` ; `src/server.cpp:517-580,668-742,709,2615,3172,4154,4600-4613` ;
  `src/serverenvironment.h:115,139-142,305-308,375,381,391,409` ; `src/serverenvironment.cpp:270-271,853+`
- Map / DB : `src/map.h:286` ; `src/mapblock.h:561,580-588` ; `src/servermap.h:23-33,42,62,203` ;
  `src/servermap.cpp:58-88,448,581-586` ; `src/database/database.h:27-54` ; `src/database/database.cpp:15-28` ;
  `src/database/database-sqlite3.cpp:235-266` ; `src/database/database-postgresql.cpp:166-209` ;
  `src/database/database-leveldb.cpp:46-85` ; `src/database/database-redis.cpp:93-187` ;
  `src/constants.h:54` ; `src/serialization.h:54-73`
- Emerge / mapgen : `src/emerge.h:36-114,116+` ; `src/emerge.cpp:172-222,292-321,369-455,514,585,604,648-665,676-760` ;
  `src/mapgen/mapgen.h:111-135` ; `src/mapgen/mapgen.cpp:148` ; `src/map_settings_manager.h:31-59`
- Protocole : `src/network/networkprotocol.h:12-15,31-40,70-88,655,685,708-715,720-788` ;
  `src/network/networkprotocol.cpp:93` ; `src/network/serverpackethandler.cpp:45-128,432-507` ;
  `src/network/clientpackethandler.cpp:63-93,291-345,584+` ; `src/client/client.cpp:982,1053-1056,1213-1220` ;
  `src/server.cpp:968,984,1360-1362,1567,1593,2898` ; `src/server/clientiface.h:292,356,365` ;
  `src/server/clientiface.cpp:85-125,369`
- Objets / joueurs / Lua : `src/server/serveractiveobject.h:68,260` ; `src/server/player_sao.cpp:357-414` ;
  `src/server/activeobjectmgr.h:32-42` ; `src/remoteplayer.h:123,153-160` ;
  `src/script/lua_api/l_object.cpp:151,1087,1146` ; `src/script/lua_api/l_env.cpp:660,683,1114,1151` ;
  `src/script/lua_api/l_mapgen.cpp` ; `src/client/clientenvironment.h:137`
- Tests : `src/unittest/` (dont `mock_server.h`) ; `games/devtest/mods/`

## 10. État de l'art upstream

- Issues : luanti#4428 « Different Dimensions / Other worlds » (dont la proposition de paramat :
  empiler les realms en Y), #4503 « Map Layering », #6975 (limites mapgen verticales/horizontales
  séparées), #8660 « Increase world size » (coords 2 octets, mods avec 4+ dimensions qui touchent
  la bordure), #9357 (bug « unfinished slice » limitant le multithread emerge au singlenode),
  PR #16634 (cap de 4 threads d'emerge).
- Mods existants prouvant le besoin : `minetest-mods/nether` (royaume souterrain, mapgen différent,
  portails), « multidimensions » (ContentDB, avec avertissements de lag).
