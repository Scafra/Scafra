<?php

declare(strict_types=1);

namespace DoctrineMigrations;

use Doctrine\DBAL\Schema\Schema;
use Doctrine\Migrations\AbstractMigration;

final class Version20260101000000 extends AbstractMigration
{
    public function up(Schema $schema): void
    {
        $books = $schema->createTable('books');
        $books->addColumn('id', 'integer', ['autoincrement' => true]);
        $books->addColumn('title', 'string', ['length' => 200]);
        $books->addColumn('author', 'string', ['length' => 100]);
        $books->setPrimaryKey(['id']);
        $books->addIndex(['author']);

        $loans = $schema->createTable('loans');
        $loans->addColumn('id', 'integer', ['autoincrement' => true]);
        $loans->addColumn('book_id', 'integer');
        $loans->addColumn('reader', 'string', ['length' => 255]);
        $loans->addColumn('due', 'datetime_immutable');
        $loans->addColumn('returned', 'boolean', ['default' => false]);
        $loans->setPrimaryKey(['id']);
        $loans->addForeignKeyConstraint('books', ['book_id'], ['id']);
        $loans->addUniqueIndex(['book_id'], 'loans_open', ['where' => 'not returned']);
    }

    public function down(Schema $schema): void
    {
        $schema->dropTable('loans');
        $schema->dropTable('books');
    }
}
