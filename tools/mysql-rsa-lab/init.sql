-- Shared caching_sha2_password account for manual UI checks on both lab servers.
-- The servers start with an empty fast-auth cache, so the first login takes full authentication.
CREATE USER IF NOT EXISTS 'rsa_user'@'%' IDENTIFIED WITH caching_sha2_password BY 'Rsa!Passw0rd';
GRANT ALL PRIVILEGES ON *.* TO 'rsa_user'@'%' WITH GRANT OPTION;
FLUSH PRIVILEGES;
