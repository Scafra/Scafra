<?php

namespace App;

use Symfony\Component\Validator\Constraints as Assert;

final readonly class Change
{
    public function __construct(#[Assert\Range(min: -100, max: 100)] public int $change)
    {
    }
}
