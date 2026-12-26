<?php

namespace App\Service;

use App\Entity\Book;
use App\Entity\Loan;
use App\Exception\BookIsOut;
use App\Message\BookLent;
use App\Repository\LoanRepository;
use Doctrine\ORM\EntityManagerInterface;
use Psr\Clock\ClockInterface;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Messenger\MessageBusInterface;

class LoanService
{
    public function __construct(
        private EntityManagerInterface $entities,
        private LoanRepository $loans,
        private MessageBusInterface $bus,
        private ClockInterface $clock,
        #[Autowire(param: 'library.loan_days')] private int $loanDays,
    ) {
    }

    public function lend(Book $book, string $reader): Loan
    {
        return $this->entities->wrapInTransaction(function () use ($book, $reader) {
            if ($this->loans->openFor($book->id)) {
                throw new BookIsOut();
            }
            $due = $this->clock->now()->modify("+{$this->loanDays} days");
            $loan = new Loan($book->id, $reader, $due);
            $this->entities->persist($loan);
            $this->entities->flush();
            // The queue is a table in the same database, so it is part of this.
            $this->bus->dispatch(new BookLent($reader, $book->title, $due));

            return $loan;
        });
    }
}
