<?php

namespace App\Entity;

use App\Repository\LoanRepository;
use Doctrine\ORM\Mapping as ORM;

#[ORM\Entity(repositoryClass: LoanRepository::class)]
#[ORM\Table(name: 'loans')]
class Loan
{
    #[ORM\Id, ORM\GeneratedValue, ORM\Column]
    public ?int $id = null;

    #[ORM\Column]
    public bool $returned = false;

    public function __construct(
        #[ORM\Column]
        public int $bookId,
        #[ORM\Column]
        public string $reader,
        #[ORM\Column]
        public \DateTimeImmutable $due,
    ) {
    }
}
