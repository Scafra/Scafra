<?php

namespace App\Controller;

use App\Entity\Book;
use App\Exception\BookIsOut;
use App\Service\LoanService;
use Symfony\Bridge\Doctrine\Attribute\MapEntity;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\Routing\Attribute\Route;
use Symfony\Component\Security\Http\Attribute\IsGranted;

class LoanController extends AbstractController
{
    #[Route('/books/{id}/loans', methods: 'POST', format: 'json')]
    #[IsGranted('IS_AUTHENTICATED_FULLY')]
    public function lend(#[MapEntity] Book $book, LoanService $loans): JsonResponse
    {
        try {
            $loan = $loans->lend($book, $this->getUser()->getUserIdentifier());
        } catch (BookIsOut $error) {
            return $this->json(['code' => 'book_is_out', 'detail' => $error->getMessage()], 409);
        }

        return $this->json($loan, 201);
    }
}
