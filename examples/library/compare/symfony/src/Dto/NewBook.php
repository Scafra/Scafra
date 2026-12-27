<?php

namespace App\Dto;

use Symfony\Component\Validator\Constraints as Assert;

class NewBook
{
    public function __construct(
        #[Assert\NotBlank, Assert\Length(max: 200)]
        public string $title = '',
        #[Assert\NotBlank, Assert\Length(max: 100)]
        public string $author = '',
    ) {
    }
}
