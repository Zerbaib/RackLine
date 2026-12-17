-- Schéma initial de Rackline.
-- Toutes les colonnes *_enc contiennent uniquement du chiffré
-- (XChaCha20-Poly1305) ; le nonce est stocké à côté.

CREATE TABLE vault_meta (
    id          TINYINT UNSIGNED NOT NULL PRIMARY KEY DEFAULT 1,
    salt        VARBINARY(64)    NOT NULL,
    m_cost      INT UNSIGNED     NOT NULL,
    t_cost      INT UNSIGNED     NOT NULL,
    p_cost      INT UNSIGNED     NOT NULL,
    check_nonce VARBINARY(24)    NOT NULL,
    check_enc   VARBINARY(128)   NOT NULL,
    CONSTRAINT vault_meta_single CHECK (id = 1)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE categories (
    id        BIGINT AUTO_INCREMENT PRIMARY KEY,
    parent_id BIGINT       NULL,
    name      VARCHAR(255) NOT NULL,
    position  INT          NOT NULL DEFAULT 0,
    CONSTRAINT fk_categories_parent FOREIGN KEY (parent_id)
        REFERENCES categories (id) ON DELETE CASCADE,
    UNIQUE KEY uq_categories_name (parent_id, name)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE credentials (
    id         BIGINT AUTO_INCREMENT PRIMARY KEY,
    name       VARCHAR(255)   NOT NULL UNIQUE,
    username   VARCHAR(255)   NOT NULL,
    secret_enc VARBINARY(4096) NOT NULL,
    nonce      VARBINARY(24)  NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE ssh_keys (
    id              BIGINT AUTO_INCREMENT PRIMARY KEY,
    name            VARCHAR(255)  NOT NULL UNIQUE,
    key_type        VARCHAR(64)   NOT NULL,
    public_key      TEXT          NOT NULL,
    private_key_enc BLOB          NOT NULL,
    nonce           VARBINARY(24) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE wg_profiles (
    id              BIGINT AUTO_INCREMENT PRIMARY KEY,
    name            VARCHAR(255)  NOT NULL UNIQUE,
    address         VARCHAR(255)  NOT NULL,
    private_key_enc VARBINARY(256) NOT NULL,
    nonce           VARBINARY(24) NOT NULL,
    peer_public_key VARCHAR(64)   NOT NULL,
    endpoint        VARCHAR(255)  NOT NULL,
    allowed_ips     TEXT          NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE hosts (
    id            BIGINT AUTO_INCREMENT PRIMARY KEY,
    category_id   BIGINT       NULL,
    name          VARCHAR(255) NOT NULL UNIQUE,
    address       VARCHAR(255) NOT NULL,
    port          SMALLINT UNSIGNED NOT NULL DEFAULT 22,
    kind          VARCHAR(16)  NOT NULL DEFAULT 'linux',
    credential_id BIGINT       NULL,
    ssh_key_id    BIGINT       NULL,
    wg_profile_id BIGINT       NULL,
    notes         TEXT         NOT NULL,
    CONSTRAINT fk_hosts_category   FOREIGN KEY (category_id)   REFERENCES categories (id)  ON DELETE SET NULL,
    CONSTRAINT fk_hosts_credential FOREIGN KEY (credential_id) REFERENCES credentials (id) ON DELETE SET NULL,
    CONSTRAINT fk_hosts_ssh_key    FOREIGN KEY (ssh_key_id)    REFERENCES ssh_keys (id)    ON DELETE SET NULL,
    CONSTRAINT fk_hosts_wg_profile FOREIGN KEY (wg_profile_id) REFERENCES wg_profiles (id) ON DELETE SET NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE known_hosts (
    host_id     BIGINT       NOT NULL,
    key_type    VARCHAR(64)  NOT NULL,
    fingerprint VARCHAR(128) NOT NULL,
    PRIMARY KEY (host_id, key_type),
    CONSTRAINT fk_known_hosts_host FOREIGN KEY (host_id) REFERENCES hosts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
