<?php

namespace App\Exception;

class BookIsOut extends \DomainException
{
    public function __construct()
    {
        parent::__construct('Another reader has the book.');
    }
}
