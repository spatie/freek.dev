<?php

declare(strict_types=1);

use Dotenv\Dotenv;

// This process runs only inside production; source credentials never leave that process.
$phase = 'configuration';
$source = null;
$target = null;

try {
    require getcwd().'/vendor/autoload.php';
    Dotenv::createImmutable(getcwd())->safeLoad();
    $environment = fn (string $name): string => (string) ($_ENV[$name] ?? $_SERVER[$name] ?? getenv($name));
    $mode = $argv[1] ?? '';
    $policy = json_decode(base64_decode($argv[2] ?? '', true), true, flags: JSON_THROW_ON_ERROR);
    $targetDatabase = 'freek_migration_test_rust';
    $sourceDatabase = 'freek_dev';
    $hostname = 'db-a2e4b5ec-f387-449e-a689-09bd199063af.eu-central-1.db.laravel.cloud';

    if (! in_array($mode, ['inspect', 'copy', 'public-names'], true)
        || rtrim($environment('APP_URL'), '/') !== 'https://freek.dev'
        || $environment('DB_DATABASE') !== $sourceDatabase
        || $environment('DB_HOST') !== $hostname
        || ! $environment('DB_USERNAME') || ! $environment('DB_PASSWORD')) {
        throw new RuntimeException('Unexpected source runtime');
    }

    $options = [
        PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
        PDO::ATTR_TIMEOUT => 7,
        PDO::ATTR_STRINGIFY_FETCHES => true,
        PDO::ATTR_EMULATE_PREPARES => false,
        PDO::MYSQL_ATTR_USE_BUFFERED_QUERY => false,
    ];
    if ($environment('MYSQL_ATTR_SSL_CA')) {
        $options[PDO::MYSQL_ATTR_SSL_CA] = $environment('MYSQL_ATTR_SSL_CA');
    }
    $source = new PDO("mysql:host={$hostname};port=3306;dbname={$sourceDatabase};charset=utf8mb4", $environment('DB_USERNAME'), $environment('DB_PASSWORD'), $options);
    if ($source->query('SELECT DATABASE()')->fetchColumn() !== $sourceDatabase) {
        throw new RuntimeException('Unexpected connected source');
    }
    $source->exec('SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ');
    $source->exec('START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY');
    if ($mode === 'public-names') {
        $phase = 'public_names_projection';
        $target = new PDO("mysql:host={$hostname};port=3306;dbname={$targetDatabase};charset=utf8mb4", $environment('DB_USERNAME'), $environment('DB_PASSWORD'), $options);
        if ($target->query('SELECT DATABASE()')->fetchColumn() !== $targetDatabase) {
            throw new RuntimeException('Unexpected connected target');
        }
        echo json_encode(refreshPublicNames($source, $target, $policy['transfer_id']), JSON_THROW_ON_ERROR).PHP_EOL;
        exit(0);
    }
    $phase = 'read_only_source_inventory';
    $inventory = $source->query("SELECT TABLE_NAME, TABLE_TYPE, ENGINE, DATA_LENGTH+INDEX_LENGTH AS estimated_bytes FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE() ORDER BY TABLE_NAME")->fetchAll(PDO::FETCH_ASSOC);
    $names = array_column($inventory, 'TABLE_NAME');
    if ($mode === 'inspect') {
        echo json_encode(['source_inventory' => $inventory, 'source_writes' => 0], JSON_THROW_ON_ERROR).PHP_EOL;
        foreach (array_diff($names, $policy['source_tables']) as $unknown) {
            $columns = $source->prepare('SELECT COLUMN_NAME,DATA_TYPE FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=? ORDER BY ORDINAL_POSITION');
            $columns->execute([$unknown]);
            echo json_encode(['unknown_table' => $unknown, 'columns' => $columns->fetchAll(PDO::FETCH_ASSOC)], JSON_THROW_ON_ERROR).PHP_EOL;
        }
    }
    if (! in_array('posts', $names, true) || ! in_array('users', $names, true)
        || ! in_array('migrations', $names, true) || array_diff($names, $policy['source_tables'])) {
        throw new RuntimeException('Source table inventory requires review');
    }
    foreach ($inventory as $table) {
        if ($table['ENGINE'] !== 'InnoDB' || $table['TABLE_TYPE'] !== 'BASE TABLE') {
            throw new RuntimeException('Source is not transactional base tables');
        }
    }
    foreach (['TRIGGERS' => 'TRIGGER_SCHEMA', 'EVENTS' => 'EVENT_SCHEMA', 'ROUTINES' => 'ROUTINE_SCHEMA'] as $catalog => $column) {
        if ((int) $source->query("SELECT COUNT(*) FROM information_schema.{$catalog} WHERE {$column}=DATABASE()")->fetchColumn() !== 0) {
            throw new RuntimeException('Executable source schema objects require review');
        }
    }
    $foreignKeysSql = 'SELECT TABLE_NAME,COLUMN_NAME,CONSTRAINT_NAME,ORDINAL_POSITION,REFERENCED_TABLE_NAME,REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA=DATABASE() AND REFERENCED_TABLE_NAME IS NOT NULL ORDER BY TABLE_NAME,CONSTRAINT_NAME,ORDINAL_POSITION';
    $foreignKeys = $source->query($foreignKeysSql)->fetchAll(PDO::FETCH_ASSOC);
    if ((int) $source->query('SELECT COUNT(*) FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA=DATABASE() AND REFERENCED_TABLE_SCHEMA<>DATABASE()')->fetchColumn() !== 0) {
        throw new RuntimeException('Cross-schema source relationships require review');
    }
    $report = ['mode' => $mode, 'source_database' => $sourceDatabase, 'target_database' => $targetDatabase,
        'private_host' => true, 'source_read_only_snapshot' => true, 'source_writes' => 0,
        'source_tables' => $names, 'foreign_key_columns' => count($foreignKeys),
        'estimated_bytes' => array_sum(array_column($inventory, 'estimated_bytes'))];
    if ($mode === 'inspect') {
        $source->rollBack();
        echo json_encode($report, JSON_THROW_ON_ERROR).PHP_EOL;
        exit(0);
    }

    $phase = 'target_identity';
    // Broad existing credentials are used only inside this bounded copy process, never by Rust.
    $target = new PDO("mysql:host={$hostname};port=3306;dbname={$targetDatabase};charset=utf8mb4", $environment('DB_USERNAME'), $environment('DB_PASSWORD'), $options);
    if ($target->query('SELECT DATABASE()')->fetchColumn() !== $targetDatabase) {
        throw new RuntimeException('Unexpected connected target');
    }
    $existing = $target->query('SHOW TABLES')->fetchAll(PDO::FETCH_COLUMN);
    if ($existing) {
        throw new RuntimeException('Refusing a nonempty target schema');
    }
    $target->exec('CREATE TABLE rust_copy_preview_state (id INT PRIMARY KEY, ready BOOLEAN NOT NULL) ENGINE=InnoDB');
    $target->exec('INSERT INTO rust_copy_preview_state (id,ready) VALUES (1,FALSE)');
    $target->exec('CREATE TABLE rust_copy_transfers (id VARCHAR(255) PRIMARY KEY) ENGINE=InnoDB');
    $identifier = bin2hex(random_bytes(16));
    $transfer = substr($identifier, 0, 8).'-'.substr($identifier, 8, 4).'-'.substr($identifier, 12, 4).'-'.substr($identifier, 16, 4).'-'.substr($identifier, 20);
    $target->prepare('INSERT INTO rust_copy_transfers (id) VALUES (?)')->execute([$transfer]);
    $phase = 'target_schema';
    $target->exec('SET SESSION FOREIGN_KEY_CHECKS=0');
    foreach ($names as $name) {
        if (! preg_match('/^[a-z][a-z0-9_]{0,63}$/D', $name)) {
            throw new RuntimeException('Invalid source table identifier');
        }
        // LIKE silently drops foreign keys; SHOW CREATE retains the original relationships.
        $ddl = $source->query("SHOW CREATE TABLE `{$name}`")->fetchAll(PDO::FETCH_NUM)[0][1];
        $ddl = str_replace("REFERENCES `{$sourceDatabase}`.", "REFERENCES `{$targetDatabase}`.", $ddl);
        $target->exec($ddl);
    }
    if ($target->query($foreignKeysSql)->fetchAll(PDO::FETCH_ASSOC) !== $foreignKeys
        || (int) $target->query('SELECT COUNT(*) FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA=DATABASE() AND REFERENCED_TABLE_SCHEMA<>DATABASE()')->fetchColumn() !== 0) {
        throw new RuntimeException('Target relationships differ from the source');
    }
    $target->exec("SET SESSION time_zone='+00:00'");
    $source->exec("SET SESSION time_zone='+00:00'");
    $target->beginTransaction();
    $started = microtime(true);
    $bytes = 0;
    $counts = [];
    foreach ($names as $name) {
        $phase = "copy_{$name}";
        $counts[$name] = ['copied' => 0, 'runtime_rows_omitted' => in_array($name, $policy['clear_tables'], true)];
        if ($counts[$name]['runtime_rows_omitted']) {
            continue;
        }
        $columns = $source->query("SHOW COLUMNS FROM `{$name}`")->fetchAll(PDO::FETCH_ASSOC);
        $columns = array_column(array_filter($columns, fn (array $column): bool =>
            ! str_contains($column['Extra'], 'VIRTUAL GENERATED')
            && ! str_contains($column['Extra'], 'STORED GENERATED')), 'Field');
        foreach ($columns as $column) {
            if (! preg_match('/^[a-zA-Z_][a-zA-Z0-9_]{0,63}$/D', $column)) {
                throw new RuntimeException('Invalid source column identifier');
            }
        }
        $quoted = '`'.implode('`,`', $columns).'`';
        $statement = $source->query("SELECT {$quoted} FROM `{$name}`");
        $batch = [];
        $batchBytes = 0;
        $flush = function () use ($target, $name, $quoted, &$batch): void {
            if (! $batch) {
                return;
            }
            $placeholders = '('.implode(',', array_fill(0, count($batch[0]), '?')).')';
            $sql = "INSERT INTO `{$name}` ({$quoted}) VALUES ".implode(',', array_fill(0, count($batch), $placeholders));
            $target->prepare($sql)->execute(array_merge(...$batch));
            $batch = [];
        };
        while ($row = $statement->fetch(PDO::FETCH_NUM)) {
            $rowBytes = array_sum(array_map(fn ($value): int => strlen((string) $value), $row));
            $bytes += $rowBytes;
            $batchBytes += $rowBytes;
            if ($bytes > 512 * 1024 * 1024 || microtime(true) - $started > 780) {
                throw new RuntimeException('Bounded copy budget exceeded');
            }
            $batch[] = $row;
            $counts[$name]['copied']++;
            if (count($batch) >= 100 || $batchBytes >= 1024 * 1024) {
                $flush();
                $batchBytes = 0;
            }
        }
        $statement->closeCursor();
        $flush();
        if ((int) $target->query("SELECT COUNT(*) FROM `{$name}`")->fetchColumn() !== $counts[$name]['copied']) {
            throw new RuntimeException('Target row count mismatch');
        }
    }
    $digest = function (PDO $connection, string $sql): string {
        $hash = hash_init('sha256');
        $statement = $connection->query($sql);
        while ($row = $statement->fetch(PDO::FETCH_ASSOC)) {
            hash_update($hash, serialize($row));
        }
        $statement->closeCursor();

        return hash_final($hash);
    };
    $publicSql = 'SELECT id,title,slug,text,html,published FROM posts WHERE published=TRUE ORDER BY id';
    $publishedHash = $digest($source, $publicSql);
    $mediaHash = $digest($source, 'SELECT * FROM media ORDER BY id');
    $source->rollBack();
    $phase = 'target_sanitation';
    foreach ($policy['sanitize'] as $sql) {
        $target->exec($sql);
    }
    foreach ($policy['checks'] as $sql) {
        if ((int) $target->query($sql)->fetchColumn() !== 0) {
            throw new RuntimeException('Target sanitation verification failed');
        }
    }
    foreach (array_intersect($names, $policy['clear_tables']) as $name) {
        if ((int) $target->query("SELECT COUNT(*) FROM `{$name}`")->fetchColumn() !== 0) {
            throw new RuntimeException('Omitted runtime state remains');
        }
    }
    if ($digest($target, $publicSql) !== $publishedHash || $digest($target, 'SELECT * FROM media ORDER BY id') !== $mediaHash) {
        throw new RuntimeException('Published content or media metadata mismatch');
    }
    if ((int) $target->query('SELECT ready FROM rust_copy_preview_state WHERE id=1')->fetchColumn() !== 0) {
        throw new RuntimeException('Target opened before native verification');
    }
    $target->exec('SET SESSION FOREIGN_KEY_CHECKS=1');
    $target->commit();
    $report += ['transfer_id' => $transfer, 'counts' => $counts, 'copied_value_bytes' => $bytes,
        'published_content_sha256' => $publishedHash, 'media_metadata_sha256' => $mediaHash,
        'sanitized' => true, 'readiness_open' => false, 'elapsed_seconds' => round(microtime(true) - $started, 2)];
    echo json_encode($report, JSON_THROW_ON_ERROR).PHP_EOL;
} catch (Throwable $exception) {
    foreach ([$source, $target] as $connection) {
        if ($connection?->inTransaction()) {
            $connection->rollBack();
        }
    }
    echo json_encode(['failed_phase' => $phase, 'error_class' => get_class($exception),
        'sqlstate' => $exception instanceof PDOException ? $exception->getCode() : null,
        'source_writes' => 0, 'readiness_open' => false], JSON_THROW_ON_ERROR).PHP_EOL;
    exit(1);
}

function refreshPublicNames(PDO $source, PDO $target, string $transfer): array
{
    $started = microtime(true);
    $target->beginTransaction();
    if ($target->query('SELECT id,ready FROM rust_copy_preview_state LOCK IN SHARE MODE')->fetchAll(PDO::FETCH_NUM) !== [['1', '1']]
        || $target->query('SELECT id FROM rust_copy_transfers FOR UPDATE')->fetchAll(PDO::FETCH_COLUMN) !== [$transfer]) {
        throw new RuntimeException('Imported readiness or transfer differs');
    }
    foreach (['TRIGGERS' => 'TRIGGER_SCHEMA', 'EVENTS' => 'EVENT_SCHEMA', 'ROUTINES' => 'ROUTINE_SCHEMA'] as $catalog => $column) {
        if ((int) $target->query("SELECT COUNT(*) FROM information_schema.{$catalog} WHERE {$column}=DATABASE()")->fetchColumn() !== 0) {
            throw new RuntimeException('Executable target schema objects rejected');
        }
    }
    if ((int) $target->query("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=DATABASE() AND (table_type<>'BASE TABLE' OR engine<>'InnoDB')")->fetchColumn() !== 0) {
        throw new RuntimeException('Nontransactional target rejected');
    }
    $disabled = "SELECT COUNT(*) FROM users WHERE password NOT LIKE 'copy-disabled:%' OR LENGTH(password)<>78 OR remember_token IS NOT NULL OR admin<>FALSE OR email<>CONCAT('copy-user-',id,'@example.invalid') OR email_verified_at IS NOT NULL OR twitter_handle IS NOT NULL";
    if ((int) $target->query($disabled)->fetchColumn() !== 0) {
        throw new RuntimeException('Target accounts must remain sanitized and disabled');
    }
    $eligible = "EXISTS (SELECT 1 FROM posts WHERE submitted_by_user_id=users.id AND published=TRUE AND archived=FALSE) OR EXISTS (SELECT 1 FROM links WHERE user_id=users.id AND status='approved')";
    $identifiers = $target->query("SELECT id FROM users WHERE {$eligible} ORDER BY id FOR UPDATE")->fetchAll(PDO::FETCH_COLUMN);
    if (! $identifiers || count($identifiers) > 2500) {
        throw new RuntimeException('Public contributor count out of bounds');
    }
    $placeholders = implode(',', array_fill(0, count($identifiers), '?'));
    $statement = $source->prepare("SELECT id,name FROM users WHERE id IN ({$placeholders}) AND ({$eligible}) ORDER BY id LIMIT 2501");
    $statement->execute($identifiers);
    $names = $statement->fetchAll(PDO::FETCH_KEY_PAIR);
    $statement->closeCursor();
    $source->rollBack();
    if (array_map('strval', array_keys($names)) !== $identifiers) {
        throw new RuntimeException('Source public contributor membership differs');
    }
    foreach ($names as $name) {
        if (! is_string($name) || trim($name) === '' || strlen($name) > 1020) {
            throw new RuntimeException('Invalid public display name');
        }
    }
    $snapshot = function () use ($target, $identifiers, $started): array {
        $tables = $target->query('SHOW TABLES')->fetchAll(PDO::FETCH_COLUMN);
        $hashes = [];
        foreach ($tables as $table) {
            if (! preg_match('/^[a-z][a-z0-9_]{0,63}$/D', $table)) {
                throw new RuntimeException('Unexpected target identifier');
            }
            $columns = $target->query("SHOW COLUMNS FROM `{$table}`")->fetchAll(PDO::FETCH_COLUMN);
            $expressions = [];
            foreach ($columns as $column) {
                if (! preg_match('/^[a-zA-Z_][a-zA-Z0-9_]{0,63}$/D', $column)) {
                    throw new RuntimeException('Unexpected target column');
                }
                $expressions[] = $table === 'users' && $column === 'name'
                    ? 'IF(id IN ('.implode(',', array_map('intval', $identifiers)).'),NULL,HEX(`name`))'
                    : "HEX(`{$column}`)";
            }
            $statement = $target->query('SELECT SHA2(JSON_ARRAY('.implode(',', $expressions)."),256) AS row_hash FROM `{$table}` ORDER BY row_hash");
            $hash = hash_init('sha256');
            while ($row = $statement->fetch(PDO::FETCH_NUM)) {
                hash_update($hash, $row[0]."\n");
                if (microtime(true) - $started > 120) {
                    throw new RuntimeException('Public names projection deadline exceeded');
                }
            }
            $statement->closeCursor();
            $hashes[$table] = hash_final($hash);
        }

        return $hashes;
    };
    $before = $snapshot();
    $update = $target->prepare('UPDATE users SET name=? WHERE id=?');
    $changed = 0;
    foreach ($names as $identifier => $name) {
        $update->execute([$name, $identifier]);
        $changed += $update->rowCount();
    }
    if ($snapshot() !== $before || (int) $target->query($disabled)->fetchColumn() !== 0) {
        throw new RuntimeException('Projection changed protected target state');
    }
    $target->commit();

    return ['eligible_public_contributors' => count($identifiers), 'changed_names' => $changed,
        'source_writes' => 0, 'source_columns' => ['id', 'name'], 'all_other_fields_preserved' => true,
        'accounts_disabled' => true, 'readiness_open' => true, 'elapsed_seconds' => round(microtime(true) - $started, 2)];
}
