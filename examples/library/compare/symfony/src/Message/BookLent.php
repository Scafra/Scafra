<?php

namespace App\Message;

class BookLent
{
    public function __construct(
        public string $reader,
        public string $title,
        public \DateTimeImmutable $due,
    ) {
    }
}
