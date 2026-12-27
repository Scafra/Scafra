<?php

namespace App\Repository;

use App\Entity\Loan;
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use Doctrine\Persistence\ManagerRegistry;

/** @extends ServiceEntityRepository<Loan> */
class LoanRepository extends ServiceEntityRepository
{
    public function __construct(ManagerRegistry $registry)
    {
        parent::__construct($registry, Loan::class);
    }

    public function openFor(int $book): ?Loan
    {
        return $this->findOneBy(['bookId' => $book, 'returned' => false]);
    }

    /** @return Loan[] */
    public function late(\DateTimeImmutable $now): array
    {
        return $this->createQueryBuilder('loan')
            ->where('loan.returned = false and loan.due < :now')
            ->setParameter('now', $now)
            ->orderBy('loan.id')
            ->getQuery()
            ->getResult();
    }
}
