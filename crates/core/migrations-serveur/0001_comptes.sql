-- Annuaire du serveur RackLine : comptes, appareils, invitations, journal.
-- Chaque compte a sa propre base (schéma Rackline habituel) ; cette base
-- ne garde que de quoi authentifier. Aucun mot de passe n'y arrive : seule
-- une clé de connexion dérivée sur le poste, hachée ici une seconde fois.

CREATE TABLE serveur_reglages (
    id     TINYINT UNSIGNED NOT NULL PRIMARY KEY DEFAULT 1,
    secret VARBINARY(32)    NOT NULL,
    CONSTRAINT serveur_reglages_single CHECK (id = 1)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE comptes (
    id            BIGINT AUTO_INCREMENT PRIMARY KEY,
    login         VARCHAR(64)    NOT NULL UNIQUE,
    -- Sel et paramètres Argon2id utilisés sur le poste.
    kdf_sel       VARBINARY(64)  NOT NULL,
    kdf_m         INT UNSIGNED   NOT NULL,
    kdf_t         INT UNSIGNED   NOT NULL,
    kdf_p         INT UNSIGNED   NOT NULL,
    -- Hachage Argon2id de la clé de connexion.
    auth_sel      VARBINARY(16)  NOT NULL,
    auth_hash     VARBINARY(32)  NOT NULL,
    auth_m        INT UNSIGNED   NOT NULL,
    auth_t        INT UNSIGNED   NOT NULL,
    auth_p        INT UNSIGNED   NOT NULL,
    -- Clé de compte chiffrée par la clé de chiffrement du poste.
    cle_nonce     VARBINARY(24)  NOT NULL,
    cle_enc       VARBINARY(128) NOT NULL,
    admin         BOOLEAN        NOT NULL DEFAULT FALSE,
    base          VARCHAR(64)    NOT NULL UNIQUE,
    echecs        INT UNSIGNED   NOT NULL DEFAULT 0,
    bloque_jusqu  BIGINT         NOT NULL DEFAULT 0,
    cree_le       BIGINT         NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE appareils (
    id         BIGINT AUTO_INCREMENT PRIMARY KEY,
    compte_id  BIGINT        NOT NULL,
    nom        VARCHAR(128)  NOT NULL,
    -- SHA-256 du jeton de l'appareil (le jeton lui-même reste sur le poste).
    jeton_hash BINARY(32)    NOT NULL UNIQUE,
    cree_le    BIGINT        NOT NULL,
    vu_le      BIGINT        NOT NULL,
    expire_le  BIGINT        NOT NULL,
    CONSTRAINT fk_appareils_compte FOREIGN KEY (compte_id)
        REFERENCES comptes (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE invitations (
    code_hash BINARY(32) NOT NULL PRIMARY KEY,
    cree_par  BIGINT     NOT NULL,
    expire_le BIGINT     NOT NULL,
    CONSTRAINT fk_invitations_compte FOREIGN KEY (cree_par)
        REFERENCES comptes (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE journal (
    id        BIGINT AUTO_INCREMENT PRIMARY KEY,
    quand     BIGINT       NOT NULL,
    compte_id BIGINT       NULL,
    evenement VARCHAR(64)  NOT NULL,
    detail    VARCHAR(255) NOT NULL DEFAULT '',
    KEY ix_journal_quand (quand)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
