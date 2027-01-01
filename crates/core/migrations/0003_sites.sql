-- Lien entre sites : chaque instance de Rackline annonce son site et les
-- adresses où la joindre ; un hôte peut être rattaché à un site.

CREATE TABLE sites (
    id   BIGINT AUTO_INCREMENT PRIMARY KEY,
    name VARCHAR(100) NOT NULL UNIQUE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Une ligne par poste qui sert de passerelle vers le réseau de son site.
-- `addresses` : adresses séparées par des espaces, `wg:` devant celles du
-- tunnel WireGuard (`wg:10.66.0.3:8487`).
CREATE TABLE instances (
    uid       CHAR(32)     NOT NULL PRIMARY KEY,
    site_id   BIGINT       NOT NULL,
    name      VARCHAR(255) NOT NULL,
    addresses VARCHAR(512) NOT NULL,
    seen_at   DATETIME     NOT NULL,
    CONSTRAINT fk_instances_site FOREIGN KEY (site_id)
        REFERENCES sites (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Sans site (NULL) : joint en direct, sinon par les sites en ligne.
ALTER TABLE hosts
    ADD COLUMN site_id BIGINT NULL,
    ADD CONSTRAINT fk_hosts_site FOREIGN KEY (site_id)
        REFERENCES sites (id) ON DELETE SET NULL;
